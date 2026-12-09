// Synchronous C wrapper over ddjvuapi: drives the message queue until each job is done
// and flattens the s-expression results, so the Rust side stays small.
#include <cstdlib>
#include <cstring>
#include <cstdio>
#include "ddjvuapi.h"
#include "miniexp.h"

struct rj_doc {
  ddjvu_context_t *ctx;
  ddjvu_document_t *doc;
  char err[256];
};

static void rj_pump(rj_doc *d, bool wait) {
  if (wait) ddjvu_message_wait(d->ctx);
  const ddjvu_message_t *m;
  while ((m = ddjvu_message_peek(d->ctx))) {
    if (m->m_any.tag == DDJVU_ERROR && m->m_error.message) {
      std::snprintf(d->err, sizeof d->err, "%s", m->m_error.message);
    }
    ddjvu_message_pop(d->ctx);
  }
}

static void rj_seterr(rj_doc *d, const char *what) {
  if (!d->err[0]) std::snprintf(d->err, sizeof d->err, "%s", what);
}

extern "C" {

const char *rj_last_error(rj_doc *d) { return d->err; }

rj_doc *rj_open(const char *path, char *err, size_t errlen) {
  rj_doc *d = (rj_doc *)std::calloc(1, sizeof *d);
  if (!d) return 0;
  d->ctx = ddjvu_context_create("rosie");
  if (!d->ctx) { std::free(d); return 0; }
  ddjvu_cache_set_size(d->ctx, 8UL << 20);
  d->doc = ddjvu_document_create_by_filename_utf8(d->ctx, path, 1);
  if (!d->doc) {
    std::snprintf(err, errlen, "cannot open %s", path);
    ddjvu_context_release(d->ctx); std::free(d);
    return 0;
  }
  while (!ddjvu_document_decoding_done(d->doc)) rj_pump(d, true);
  rj_pump(d, false);
  if (ddjvu_document_decoding_error(d->doc)) {
    std::snprintf(err, errlen, "%s", d->err[0] ? d->err : "not a valid DjVu document");
    ddjvu_document_release(d->doc);
    ddjvu_context_release(d->ctx); std::free(d);
    return 0;
  }
  return d;
}

void rj_close(rj_doc *d) {
  if (!d) return;
  ddjvu_document_release(d->doc);
  ddjvu_context_release(d->ctx);
  std::free(d);
}

int rj_page_count(rj_doc *d) { return ddjvu_document_get_pagenum(d->doc); }

int rj_page_info(rj_doc *d, int page, int *w, int *h, int *dpi) {
  ddjvu_pageinfo_t info;
  ddjvu_status_t r;
  d->err[0] = 0;
  while ((r = ddjvu_document_get_pageinfo(d->doc, page, &info)) < DDJVU_JOB_OK) rj_pump(d, true);
  if (r >= DDJVU_JOB_FAILED) { rj_seterr(d, "cannot read page info"); return -1; }
  bool swap = (info.rotation & 1) != 0;  // initial rotation 0..3 (quarter turns)
  *w = swap ? info.height : info.width;
  *h = swap ? info.width : info.height;
  *dpi = info.dpi;
  return 0;
}

// Renders page into a malloc'd 8-bit grey buffer, fitted inside max_w x max_h.
unsigned char *rj_render(rj_doc *d, int page, int max_w, int max_h, int *ow, int *oh) {
  d->err[0] = 0;
  ddjvu_page_t *pg = ddjvu_page_create_by_pageno(d->doc, page);
  if (!pg) { rj_seterr(d, "cannot create page"); return 0; }
  while (!ddjvu_page_decoding_done(pg)) rj_pump(d, true);
  rj_pump(d, false);
  unsigned char *buf = 0;
  if (ddjvu_page_decoding_error(pg)) { rj_seterr(d, "page decoding failed"); goto done; }
  {
    int pw = ddjvu_page_get_width(pg), ph = ddjvu_page_get_height(pg);
    if (pw <= 0 || ph <= 0 || max_w <= 0 || max_h <= 0) { rj_seterr(d, "bad page size"); goto done; }
    // Fit inside, keep aspect ratio (integer math, rounded, at least 1).
    long w = max_w, h = ((long)ph * max_w + pw / 2) / pw;
    if (h > max_h) { h = max_h; w = ((long)pw * max_h + ph / 2) / ph; }
    if (w < 1) w = 1;
    if (h < 1) h = 1;
    ddjvu_format_t *fmt = ddjvu_format_create(DDJVU_FORMAT_GREY8, 0, 0);
    if (!fmt) { rj_seterr(d, "out of memory"); goto done; }
    ddjvu_format_set_row_order(fmt, 1);
    buf = (unsigned char *)std::malloc((size_t)w * (size_t)h);
    if (buf) {
      ddjvu_rect_t rect;
      rect.x = 0; rect.y = 0; rect.w = (unsigned)w; rect.h = (unsigned)h;
      if (!ddjvu_page_render(pg, DDJVU_RENDER_COLOR, &rect, &rect, fmt, (unsigned long)w, (char *)buf)) {
        std::memset(buf, 255, (size_t)w * (size_t)h);  // nothing to draw: blank page
      }
      *ow = (int)w; *oh = (int)h;
    } else {
      rj_seterr(d, "out of memory");
    }
    ddjvu_format_release(fmt);
  }
done:
  ddjvu_page_release(pg);
  return buf;
}

typedef void (*rj_outline_cb)(void *ctx, int level, const char *title, const char *dest);

static void walk_outline(miniexp_t list, int level, rj_outline_cb cb, void *ctx) {
  for (; miniexp_consp(list); list = miniexp_cdr(list)) {
    miniexp_t item = miniexp_car(list);
    if (!miniexp_consp(item)) continue;
    miniexp_t t = miniexp_car(item);
    miniexp_t u = miniexp_cadr(item);
    if (miniexp_stringp(t)) {
      cb(ctx, level, miniexp_to_str(t), miniexp_stringp(u) ? miniexp_to_str(u) : "");
    }
    walk_outline(miniexp_cdr(miniexp_cdr(item)), level + 1, cb, ctx);
  }
}

void rj_outline(rj_doc *d, rj_outline_cb cb, void *ctx) {
  miniexp_t r;
  while ((r = ddjvu_document_get_outline(d->doc)) == miniexp_dummy) rj_pump(d, true);
  // (bookmarks ("title" "#dest" children...) ...)
  if (miniexp_consp(r)) walk_outline(miniexp_cdr(r), 0, cb, ctx);
  if (r != miniexp_dummy) ddjvu_miniexp_release(d->doc, r);
}

int rj_page_from_dest(rj_doc *d, const char *dest) {
  if (!dest || dest[0] != '#') return -1;
  const char *s = dest + 1;
  char *end = 0;
  long n = std::strtol(s, &end, 10);
  if (end != s && *end == 0 && n >= 1) return (int)n - 1;  // "#12": 1-based page number
  if (*s == '+' || *s == '-') return -1;                    // relative links: unsupported
  int p = ddjvu_document_search_pageno(d->doc, s);
  return p >= 0 ? p : -1;
}

// Returns a malloc'd string or 0.
char *rj_metadata(rj_doc *d, const char *key) {
  miniexp_t a;
  while ((a = ddjvu_document_get_anno(d->doc, 1)) == miniexp_dummy) rj_pump(d, true);
  if (!miniexp_consp(a)) return 0;
  const char *v = ddjvu_anno_get_metadata(a, miniexp_symbol(key));
  char *out = v ? strdup(v) : 0;
  ddjvu_miniexp_release(d->doc, a);
  return out;
}

static void collect_text(miniexp_t e, char **buf, size_t *len) {
  // Zone: (type x0 y0 x1 y1 child...), child is a zone or a string.
  if (miniexp_stringp(e)) {
    const char *s = miniexp_to_str(e);
    size_t n = std::strlen(s);
    *buf = (char *)std::realloc(*buf, *len + n + 1);
    if (!*buf) return;
    std::memcpy(*buf + *len, s, n + 1);
    *len += n;
  }
}

// Page text as UTF-8, or 0 when the page has none. Free with free().
char *rj_page_text(rj_doc *d, int page) {
  miniexp_t r;
  while ((r = ddjvu_document_get_pagetext(d->doc, page, "page")) == miniexp_dummy) rj_pump(d, true);
  char *buf = 0;
  size_t len = 0;
  if (miniexp_consp(r)) {
    // With maxdetail "page" the zone is (page x0 y0 x1 y1 "text").
    miniexp_t e = miniexp_nth(5, r);
    collect_text(e, &buf, &len);
  }
  if (r != miniexp_dummy) ddjvu_miniexp_release(d->doc, r);
  if (buf && len == 0) { std::free(buf); buf = 0; }
  return buf;
}

}  // extern "C"
