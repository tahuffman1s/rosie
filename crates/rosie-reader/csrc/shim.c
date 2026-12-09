/* Thin wrapper around MuPDF: all fz_try/fz_catch lives here, Rust sees plain functions. */
#include <mupdf/fitz.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <pthread.h>
#include "shim.h"

struct rr_doc {
	fz_context *ctx;
	fz_document *doc;
	int reflowable;
	int pages;
	char css[8192];
	char err[512];
	/* How the document was opened, to open it again (see open_source). */
	int src_kind;
	char *src_path, *src_magic, *src_suffix;
	unsigned char *src_data;
	size_t src_len;
	int epub;
};

/* MuPDF's harfbuzz keeps a process-wide context pointer that is only safe behind the
 * context locks, so all contexts share one set of mutexes. Costs nothing single-threaded. */
static pthread_mutex_t g_locks[FZ_LOCK_MAX] = { [0 ... FZ_LOCK_MAX - 1] = PTHREAD_MUTEX_INITIALIZER };
static void lock_fn(void *user, int lock) { (void)user; pthread_mutex_lock(&g_locks[lock]); }
static void unlock_fn(void *user, int lock) { (void)user; pthread_mutex_unlock(&g_locks[lock]); }
static fz_locks_context g_lockctx = { NULL, lock_fn, unlock_fn };

static void quiet(void *user, const char *message) { (void)user; (void)message; }

static void set_err(rr_doc *d, const char *msg)
{
	snprintf(d->err, sizeof d->err, "%s", msg ? msg : "unknown error");
}

const char *rr_error(const rr_doc *d) { return d->err; }

static void free_source(rr_doc *d)
{
	free(d->src_path); free(d->src_magic); free(d->src_suffix); free(d->src_data);
	d->src_path = d->src_magic = d->src_suffix = NULL;
	d->src_data = NULL;
}

/* kind 0: path (magic, if given, overrides the handler choice), 1: memory,
 * 2: first entry of the zip at path whose name ends with `suffix`. */
/* Opens d->doc from the source recorded in d (kept so a style change can reopen it: MuPDF
 * reads the user style sheet when it parses FB2, MOBI, HTML and TXT, not on relayout).
 * Returns 0, or -1 with the message in d->err. */
static int open_source(rr_doc *d)
{
	fz_stream *stm = NULL;
	fz_buffer *buf = NULL;
	fz_archive *zip = NULL;
	int rc = 0;
	fz_var(stm); fz_var(buf); fz_var(zip);
	fz_try(d->ctx)
	{
		if (d->src_kind == 1) {
			buf = fz_new_buffer_from_copied_data(d->ctx, d->src_data, d->src_len);
			stm = fz_open_buffer(d->ctx, buf);
			d->doc = fz_open_document_with_stream(d->ctx, d->src_magic, stm);
		} else if (d->src_kind == 2) {
			int i, n, found = 0;
			size_t sl = strlen(d->src_suffix);
			zip = fz_open_archive(d->ctx, d->src_path);
			n = fz_count_archive_entries(d->ctx, zip);
			for (i = 0; i < n && !found; i++) {
				const char *name = fz_list_archive_entry(d->ctx, zip, i);
				size_t nl = name ? strlen(name) : 0;
				if (nl >= sl && fz_strcasecmp(name + nl - sl, d->src_suffix) == 0) {
					buf = fz_read_archive_entry(d->ctx, zip, name);
					found = 1;
				}
			}
			if (!found)
				fz_throw(d->ctx, FZ_ERROR_FORMAT, "no %s entry in archive", d->src_suffix);
			stm = fz_open_buffer(d->ctx, buf);
			d->doc = fz_open_document_with_stream(d->ctx, d->src_magic, stm);
		} else if (d->src_magic) {
			stm = fz_open_file(d->ctx, d->src_path);
			d->doc = fz_open_document_with_stream(d->ctx, d->src_magic, stm);
		} else {
			d->doc = fz_open_document(d->ctx, d->src_path);
		}
		d->reflowable = fz_is_document_reflowable(d->ctx, d->doc);
		if (!d->reflowable)
			d->pages = fz_count_pages(d->ctx, d->doc);
		else {
			char fmt[32] = "";
			fz_lookup_metadata(d->ctx, d->doc, FZ_META_FORMAT, fmt, sizeof fmt);
			d->epub = strncmp(fmt, "EPUB", 4) == 0;
		}
	}
	fz_always(d->ctx)
	{
		fz_drop_stream(d->ctx, stm);
		fz_drop_buffer(d->ctx, buf);
		fz_drop_archive(d->ctx, zip);
	}
	fz_catch(d->ctx)
	{
		set_err(d, fz_caught_message(d->ctx));
		rc = -1;
	}
	return rc;
}

static rr_doc *open_any(int kind, const char *path, const void *data, size_t len, const char *magic,
                        const char *suffix, char *err, size_t errlen)
{
	rr_doc *d = calloc(1, sizeof *d);
	if (!d) { snprintf(err, errlen, "out of memory"); return NULL; }
	d->ctx = fz_new_context(NULL, &g_lockctx, 16 << 20);
	if (!d->ctx) { snprintf(err, errlen, "cannot create MuPDF context"); free(d); return NULL; }
	fz_set_warning_callback(d->ctx, quiet, NULL);
	fz_set_error_callback(d->ctx, quiet, NULL);
	d->src_kind = kind;
	d->src_path = path ? strdup(path) : NULL;
	d->src_magic = magic ? strdup(magic) : NULL;
	d->src_suffix = suffix ? strdup(suffix) : NULL;
	if (kind == 1) {
		d->src_data = malloc(len ? len : 1);
		if (d->src_data) memcpy(d->src_data, data, len);
		d->src_len = len;
	}
	fz_register_document_handlers(d->ctx);
	if (open_source(d) != 0) {
		snprintf(err, errlen, "%s", d->err);
		free_source(d);
		fz_drop_context(d->ctx);
		free(d);
		return NULL;
	}
	return d;
}

rr_doc *rr_open(const char *path, const char *magic, char *err, size_t errlen)
{
	return open_any(0, path, NULL, 0, magic, NULL, err, errlen);
}

rr_doc *rr_open_mem(const unsigned char *data, size_t len, const char *magic, char *err, size_t errlen)
{
	return open_any(1, NULL, data, len, magic, NULL, err, errlen);
}

rr_doc *rr_open_zip_entry(const char *path, const char *suffix, const char *magic, char *err, size_t errlen)
{
	return open_any(2, path, NULL, 0, magic, suffix, err, errlen);
}

/* Only the archive formats comics use (RAR4, RAR5); see build.rs. Replaces
 * archive_read_support_format_all in MuPDF's libarchive glue. */
#ifdef ROSIE_LIBARCHIVE
#include <archive.h>
int rosie_la_formats(struct archive *a)
{
	archive_read_support_format_rar(a);
	archive_read_support_format_rar5(a);
	return ARCHIVE_OK;
}
#endif

void rr_close(rr_doc *d)
{
	if (!d) return;
	fz_drop_document(d->ctx, d->doc);
	fz_drop_context(d->ctx);
	free_source(d);
	free(d);
}

int rr_is_reflowable(rr_doc *d) { return d->reflowable; }

/* ---- Hyphenation: Liang patterns (English), used by a patch of MuPDF's html-parse.c
 * (build.rs) that asks for soft hyphens (U+00AD) inside long words. ---- */
#include "hyph_en.h"

__thread int rr_hyph_on;

typedef struct { unsigned short child, next; unsigned short pat; char ch; } hnode;
static hnode *g_hn;
static int g_hn_len, g_hn_cap;

static int hn_new(char ch)
{
	if (g_hn_len == g_hn_cap) {
		int cap = g_hn_cap ? g_hn_cap * 2 : 4096;
		hnode *n = realloc(g_hn, (size_t)cap * sizeof *n);
		if (!n) return -1;
		g_hn = n;
		g_hn_cap = cap;
	}
	hnode *n = &g_hn[g_hn_len];
	n->child = n->next = n->pat = 0;
	n->ch = ch;
	return g_hn_len++;
}

static int hn_child(int node, char ch, int create)
{
	for (int c = g_hn[node].child; c; c = g_hn[c].next)
		if (g_hn[c].ch == ch) return c;
	if (!create) return 0;
	int c = hn_new(ch);
	if (c < 0) return 0;
	g_hn[c].next = g_hn[node].child;
	g_hn[node].child = (unsigned short)c;
	return c;
}

static void hyph_init(void)
{
	if (g_hn) return;
	hn_new(0); /* node 0: root, and the "none" link */
	for (unsigned i = 0; i < sizeof hyph_en_patterns / sizeof *hyph_en_patterns; i++) {
		const char *p = hyph_en_patterns[i];
		int node = 0;
		for (; *p; p++) {
			if (*p >= '0' && *p <= '9') continue;
			node = hn_child(node, *p, 1);
			if (!node) return;
		}
		g_hn[node].pat = (unsigned short)(i + 1);
	}
}

/* Break opportunities of the ASCII-letter word w[0..n): brk[i] != 0 means a hyphen may go
 * before w[i] (1 <= i < n). Patterns are applied to ".word.". */
static void hyph_word(const char *w, int n, unsigned char *brk)
{
	char t[66];
	unsigned char v[66];
	int len = n + 2;
	t[0] = '.';
	for (int i = 0; i < n; i++) t[i + 1] = (char)((w[i] >= 'A' && w[i] <= 'Z') ? w[i] + 32 : w[i]);
	t[n + 1] = '.';
	memset(v, 0, sizeof v);
	for (int i = 0; i < len; i++) {
		int node = 0;
		for (int j = i; j < len; j++) {
			node = hn_child(node, t[j], 0);
			if (!node) break;
			if (g_hn[node].pat) {
				/* the pattern's digits: the digit before letter k sits between t[i+k-1] and t[i+k] */
				const char *p = hyph_en_patterns[g_hn[node].pat - 1];
				int k = 0;
				for (; *p; p++) {
					if (*p >= '0' && *p <= '9') {
						int pos = i + k; /* value for the gap before t[pos] */
						if (pos < 66 && *p - '0' > v[pos]) v[pos] = (unsigned char)(*p - '0');
					} else
						k++;
				}
			}
		}
	}
	/* gap before t[k+1] = before w[k]; odd values break; keep 2 letters left, 3 right */
	for (int k = 0; k < n; k++) brk[k] = (k >= 2 && k <= n - 3 && (v[k + 1] & 1)) ? 1 : 0;
}

/* Copies the `len` bytes of `in` to `out` with U+00AD inserted at hyphenation points of the
 * ASCII-letter runs of 6+ letters. Returns 1 when something was inserted. */
int rr_hyphenate_word(const char *in, size_t len, char *out, size_t outsz)
{
	size_t o = 0;
	int any = 0;
	hyph_init();
	if (!g_hn || len * 3 + 4 > outsz) return 0;
	for (size_t i = 0; i < len;) {
		unsigned char c = (unsigned char)in[i];
		int alpha = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
		if (!alpha) { out[o++] = in[i++]; continue; }
		size_t j = i;
		while (j < len && (((unsigned char)in[j] >= 'a' && (unsigned char)in[j] <= 'z') || ((unsigned char)in[j] >= 'A' && (unsigned char)in[j] <= 'Z'))) j++;
		int n = (int)(j - i);
		int clean = n >= 6 && n <= 60 && (i == 0 || (unsigned char)in[i - 1] < 0x80) && (j == len || (unsigned char)in[j] < 0x80);
		unsigned char brk[64];
		if (clean) hyph_word(in + i, n, brk);
		for (int k = 0; k < n; k++) {
			if (clean && brk[k]) { out[o++] = (char)0xC2; out[o++] = (char)0xAD; any = 1; }
			out[o++] = in[i + k];
		}
		i = j;
	}
	out[o] = 0;
	return any;
}

/* The CSS (user style sheet) comes from Rust; `hyphenate` turns on soft hyphens. */
int rr_layout(rr_doc *d, unsigned w_px, unsigned h_px, unsigned dpi, float font_pt, const char *user_css, int hyphenate)
{
	char key[sizeof d->css];
	float k = 72.0f / (float)(dpi ? dpi : 150);
	d->err[0] = 0;
	if (!d->reflowable) return 0;
	snprintf(key, sizeof key, "%c%s", hyphenate ? 'H' : 'h', user_css ? user_css : "");
	fz_try(d->ctx)
	{
		fz_set_use_document_css(d->ctx, 1);
		fz_set_user_css(d->ctx, key + 1);
		/* MuPDF caches each parsed chapter in the store keyed only by document and
		 * chapter, so a CSS-only change (margin, spacing, font, hyphenation) needs the store
		 * emptied. */
		if (strcmp(key, d->css) != 0) {
			fz_empty_store(d->ctx);
			snprintf(d->css, sizeof d->css, "%s", key);
			rr_hyph_on = hyphenate;
			if (!d->epub) {
				/* Not EPUB: the style sheet is read when the document is parsed. */
				fz_drop_document(d->ctx, d->doc);
				d->doc = NULL;
				if (open_source(d) != 0) {
					fz_throw(d->ctx, FZ_ERROR_GENERIC, "%s", d->err);
				}
			}
		}
		rr_hyph_on = hyphenate;
		fz_layout_document(d->ctx, d->doc, (float)w_px * k, (float)h_px * k, font_pt);
		d->pages = fz_count_pages(d->ctx, d->doc);
	}
	fz_catch(d->ctx)
	{
		set_err(d, fz_caught_message(d->ctx));
		return -1;
	}
	return 0;
}

int rr_page_count(rr_doc *d) { return d->pages; }

/* The transform that fits `bounds` inside w x h; also gives the pixmap size and offset. */
static fz_matrix fit(fz_rect b, unsigned w, unsigned h, int *iw, int *ih, int *ox, int *oy)
{
	float bw = b.x1 - b.x0, bh = b.y1 - b.y0;
	if (bw < 1) bw = 1;
	if (bh < 1) bh = 1;
	float s = fminf((float)w / bw, (float)h / bh);
	*iw = (int)(bw * s + 0.5f);
	*ih = (int)(bh * s + 0.5f);
	if (*iw < 1) *iw = 1;
	if (*ih < 1) *ih = 1;
	if (*iw > (int)w) *iw = (int)w;
	if (*ih > (int)h) *ih = (int)h;
	*ox = ((int)w - *iw) / 2;
	*oy = ((int)h - *ih) / 2;
	fz_matrix m = fz_translate(-b.x0, -b.y0);
	return fz_concat(m, fz_scale((float)*iw / bw, (float)*ih / bh));
}

int rr_render(rr_doc *d, int page, unsigned w, unsigned h, unsigned char *out)
{
	fz_page *pg = NULL;
	fz_pixmap *pix = NULL;
	fz_device *dev = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg); fz_var(pix); fz_var(dev);
	fz_try(d->ctx)
	{
		fz_rect b;
		int iw, ih, ox, oy;
		fz_matrix m;
		pg = fz_load_page(d->ctx, d->doc, page);
		b = fz_bound_page(d->ctx, pg);
		m = fit(b, w, h, &iw, &ih, &ox, &oy);
		pix = fz_new_pixmap(d->ctx, fz_device_gray(d->ctx), iw, ih, NULL, 0);
		fz_clear_pixmap_with_value(d->ctx, pix, 255);
		dev = fz_new_draw_device(d->ctx, m, pix);
		fz_run_page(d->ctx, pg, dev, fz_identity, NULL);
		fz_close_device(d->ctx, dev);
		memset(out, 255, (size_t)w * h);
		unsigned char *src = fz_pixmap_samples(d->ctx, pix);
		int stride = fz_pixmap_stride(d->ctx, pix);
		for (int y = 0; y < ih; y++)
			memcpy(out + (size_t)(oy + y) * w + ox, src + (size_t)y * stride, (size_t)iw);
	}
	fz_always(d->ctx)
	{
		fz_drop_device(d->ctx, dev);
		fz_drop_pixmap(d->ctx, pix);
		fz_drop_page(d->ctx, pg);
	}
	fz_catch(d->ctx)
	{
		set_err(d, fz_caught_message(d->ctx));
		rc = -1;
	}
	return rc;
}

static int resolve_page(rr_doc *d, fz_outline *o)
{
	fz_location loc = o->page;
	if (loc.chapter < 0 && o->uri)
		loc = fz_resolve_link(d->ctx, d->doc, o->uri, NULL, NULL);
	if (loc.chapter < 0 || loc.page < 0)
		return -1;
	return fz_page_number_from_location(d->ctx, d->doc, loc);
}

static void walk(rr_doc *d, fz_outline *o, int level, rr_toc_cb cb, void *user)
{
	for (; o; o = o->next) {
		int page = -1;
		fz_var(page);
		fz_var(o);
		fz_try(d->ctx) page = resolve_page(d, o);
		fz_catch(d->ctx) page = -1;
		cb(user, o->title ? o->title : "", level, page);
		if (o->down) walk(d, o->down, level + 1, cb, user);
	}
}

int rr_toc(rr_doc *d, rr_toc_cb cb, void *user)
{
	fz_outline *o = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(o);
	fz_try(d->ctx)
	{
		o = fz_load_outline(d->ctx, d->doc);
		walk(d, o, 0, cb, user);
	}
	fz_always(d->ctx) fz_drop_outline(d->ctx, o);
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

int rr_location(rr_doc *d, int page, int *chapter, int *page_in_chapter, int *chapter_pages)
{
	int rc = 0;
	d->err[0] = 0;
	fz_try(d->ctx)
	{
		fz_location loc = fz_location_from_page_number(d->ctx, d->doc, page);
		*chapter = loc.chapter;
		*page_in_chapter = loc.page;
		*chapter_pages = fz_count_chapter_pages(d->ctx, d->doc, loc.chapter);
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

int rr_page_of(rr_doc *d, int chapter, double offset)
{
	int page = -1;
	d->err[0] = 0;
	fz_var(page); fz_var(chapter); fz_var(offset);
	fz_try(d->ctx)
	{
		int chapters = fz_count_chapters(d->ctx, d->doc);
		if (chapter >= chapters) { chapter = chapters - 1; offset = 1.0; }
		if (chapter < 0) chapter = 0;
		int n = fz_count_chapter_pages(d->ctx, d->doc, chapter);
		int p = (int)floor(offset * n);
		if (p >= n) p = n - 1;
		if (p < 0) p = 0;
		page = fz_page_number_from_location(d->ctx, d->doc, fz_make_location(chapter, p));
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); page = -1; }
	return page;
}

int rr_search(rr_doc *d, int page, const char *needle, unsigned w, unsigned h, int *rects, int max_rects)
{
	fz_page *pg = NULL;
	fz_quad quads[128];
	int marks[128];
	int n = 0;
	d->err[0] = 0;
	if (max_rects > 128) max_rects = 128;
	fz_var(pg); fz_var(n);
	fz_try(d->ctx)
	{
		int iw, ih, ox, oy;
		pg = fz_load_page(d->ctx, d->doc, page);
		fz_matrix m = fit(fz_bound_page(d->ctx, pg), w, h, &iw, &ih, &ox, &oy);
		n = fz_search_page(d->ctx, pg, needle, marks, quads, max_rects);
		for (int i = 0; i < n; i++) {
			fz_rect r = fz_transform_rect(fz_rect_from_quad(quads[i]), m);
			int x0 = (int)floorf(r.x0) + ox, y0 = (int)floorf(r.y0) + oy;
			int x1 = (int)ceilf(r.x1) + ox, y1 = (int)ceilf(r.y1) + oy;
			rects[4 * i] = x0;
			rects[4 * i + 1] = y0;
			rects[4 * i + 2] = x1 - x0;
			rects[4 * i + 3] = y1 - y0;
		}
	}
	fz_always(d->ctx) fz_drop_page(d->ctx, pg);
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); n = -1; }
	return n;
}

int rr_metadata(rr_doc *d, const char *key, char *buf, size_t size)
{
	int n = 0;
	buf[0] = 0;
	fz_var(n);
	fz_try(d->ctx) n = fz_lookup_metadata(d->ctx, d->doc, key, buf, size);
	fz_catch(d->ctx) n = -1;
	if (n < 0) { buf[0] = 0; return 0; }
	return (int)strlen(buf);
}

/* Reads one entry of the zip at path into malloc'd memory (free with rr_free).
 * Returns 0, or -1 if the archive or entry is missing. */
int rr_zip_read(const char *path, const char *name, unsigned char **out, size_t *len)
{
	fz_context *ctx = fz_new_context(NULL, &g_lockctx, 8 << 20);
	fz_archive *zip = NULL;
	fz_buffer *buf = NULL;
	int rc = -1;
	if (!ctx) return -1;
	fz_set_warning_callback(ctx, quiet, NULL);
	fz_set_error_callback(ctx, quiet, NULL);
	fz_var(zip); fz_var(buf); fz_var(rc);
	fz_try(ctx)
	{
		unsigned char *data;
		size_t n;
		zip = fz_open_archive(ctx, path);
		if (!fz_has_archive_entry(ctx, zip, name))
			fz_throw(ctx, FZ_ERROR_FORMAT, "no entry");
		buf = fz_read_archive_entry(ctx, zip, name);
		n = fz_buffer_storage(ctx, buf, &data);
		*out = malloc(n ? n : 1);
		if (!*out)
			fz_throw(ctx, FZ_ERROR_SYSTEM, "out of memory");
		memcpy(*out, data, n);
		*len = n;
		rc = 0;
	}
	fz_always(ctx)
	{
		fz_drop_buffer(ctx, buf);
		fz_drop_archive(ctx, zip);
	}
	fz_catch(ctx)
		rc = -1;
	fz_drop_context(ctx);
	return rc;
}

void rr_free(void *p) { free(p); }

/* ---- Reader controls (view.rs): word boxes, links, content bounds, region render, PDF lines ---- */

static void rect_px(fz_rect r, fz_matrix m, int ox, int oy, int *o)
{
	r = fz_transform_rect(r, m);
	int x0 = (int)floorf(r.x0) + ox, y0 = (int)floorf(r.y0) + oy;
	int x1 = (int)ceilf(r.x1) + ox, y1 = (int)ceilf(r.y1) + oy;
	o[0] = x0; o[1] = y0; o[2] = x1 - x0; o[3] = y1 - y0;
}

static int is_space_rune(int c)
{
	return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == 0xA0 || c == 0x2009 || c == 0x200A || c == 0x202F;
}

int rr_page_bounds(rr_doc *d, int page, float *out)
{
	fz_page *pg = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg);
	fz_try(d->ctx)
	{
		fz_rect b;
		pg = fz_load_page(d->ctx, d->doc, page);
		b = fz_bound_page(d->ctx, pg);
		out[0] = b.x0; out[1] = b.y0; out[2] = b.x1; out[3] = b.y1;
	}
	fz_always(d->ctx) fz_drop_page(d->ctx, pg);
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

int rr_words(rr_doc *d, int page, unsigned w, unsigned h, rr_word_cb cb, void *user)
{
	fz_page *pg = NULL;
	fz_stext_page *st = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg); fz_var(st);
	fz_try(d->ctx)
	{
		int iw, ih, ox, oy;
		fz_stext_block *b;
		pg = fz_load_page(d->ctx, d->doc, page);
		fz_matrix m = fit(fz_bound_page(d->ctx, pg), w, h, &iw, &ih, &ox, &oy);
		st = fz_new_stext_page_from_page(d->ctx, pg, NULL);
		for (b = st->first_block; b; b = b->next) {
			fz_stext_line *l;
			if (b->type != FZ_STEXT_BLOCK_TEXT) continue;
			for (l = b->u.t.first_line; l; l = l->next) {
				fz_stext_char *c = l->first_char;
				while (c) {
					char text[256];
					int n = 0, any = 0;
					fz_rect r = fz_empty_rect;
					while (c && is_space_rune(c->c)) c = c->next;
					while (c && !is_space_rune(c->c)) {
						fz_rect cr = fz_rect_from_quad(c->quad);
						r = any ? fz_union_rect(r, cr) : cr;
						any = 1;
						if (n + 4 < (int)sizeof text) n += fz_runetochar(text + n, c->c ? c->c : 0xFFFD);
						c = c->next;
					}
					if (any && n > 0) {
						int o[4];
						text[n] = 0;
						rect_px(r, m, ox, oy, o);
						cb(user, text, o[0], o[1], o[2], o[3]);
					}
				}
			}
		}
	}
	fz_always(d->ctx) { fz_drop_stext_page(d->ctx, st); fz_drop_page(d->ctx, pg); }
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

int rr_links(rr_doc *d, int page, unsigned w, unsigned h, rr_link_cb cb, void *user)
{
	fz_page *pg = NULL;
	fz_link *links = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg); fz_var(links);
	fz_try(d->ctx)
	{
		int iw, ih, ox, oy;
		fz_link *l;
		pg = fz_load_page(d->ctx, d->doc, page);
		fz_matrix m = fit(fz_bound_page(d->ctx, pg), w, h, &iw, &ih, &ox, &oy);
		links = fz_load_links(d->ctx, pg);
		for (l = links; l; l = l->next) {
			int o[4], tpage = -1;
			float ty = -1.0f;
			if (!l->uri) continue;
			rect_px(l->rect, m, ox, oy, o);
			if (!fz_is_external_link(d->ctx, l->uri)) {
				fz_try(d->ctx)
				{
					fz_link_dest dest = fz_resolve_link_dest(d->ctx, d->doc, l->uri);
					if (dest.loc.chapter >= 0 && dest.loc.page >= 0) {
						tpage = fz_page_number_from_location(d->ctx, d->doc, dest.loc);
						if (tpage >= 0 && (dest.type == FZ_LINK_DEST_XYZ || dest.type == FZ_LINK_DEST_FIT_H ||
						                   dest.type == FZ_LINK_DEST_FIT_BH || dest.type == FZ_LINK_DEST_FIT_R)) {
							fz_page *tp = fz_load_page(d->ctx, d->doc, tpage);
							fz_rect tb = fz_bound_page(d->ctx, tp);
							fz_drop_page(d->ctx, tp);
							if (tb.y1 > tb.y0 && dest.y == dest.y) {
								ty = (dest.y - tb.y0) / (tb.y1 - tb.y0);
								if (ty < 0) ty = 0;
								if (ty > 1) ty = 1;
							}
						}
					}
				}
				fz_catch(d->ctx) { tpage = -1; ty = -1.0f; }
			}
			cb(user, o[0], o[1], o[2], o[3], l->uri, tpage, ty);
		}
	}
	fz_always(d->ctx) { fz_drop_link(d->ctx, links); fz_drop_page(d->ctx, pg); }
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

/* Text on `page` from vertical position y_frac (0..1 of the page height) on: starts at the
 * first line that reaches below that point, takes whole blocks (paragraphs) until max_chars
 * or a paragraph with real text has been read (a bare footnote number does not count).
 * Returns the length written to buf (NUL terminated), or -1. */
int rr_text_from(rr_doc *d, int page, float y_frac, int max_chars, char *buf, size_t size)
{
	fz_page *pg = NULL;
	fz_stext_page *st = NULL;
	size_t len = 0;
	int rc = 0;
	d->err[0] = 0;
	if (size == 0) return -1;
	buf[0] = 0;
	fz_var(pg); fz_var(st); fz_var(len);
	fz_try(d->ctx)
	{
		fz_rect bd;
		float ytop;
		int started = 0, chars = 0, done = 0, words_in_block;
		fz_stext_block *b;
		pg = fz_load_page(d->ctx, d->doc, page);
		bd = fz_bound_page(d->ctx, pg);
		ytop = bd.y0 + y_frac * (bd.y1 - bd.y0);
		st = fz_new_stext_page_from_page(d->ctx, pg, NULL);
		for (b = st->first_block; b && !done; b = b->next) {
			fz_stext_line *l;
			size_t block_start = len;
			if (b->type != FZ_STEXT_BLOCK_TEXT) continue;
			if (!started && b->bbox.y1 <= ytop + 0.5f) continue;
			words_in_block = 0;
			for (l = b->u.t.first_line; l && !done; l = l->next) {
				fz_stext_char *c;
				if (!started && l->bbox.y1 <= ytop + 0.5f) continue;
				started = 1;
				if (len > block_start && len + 1 < size) buf[len++] = ' ';
				for (c = l->first_char; c; c = c->next) {
					char tmp[8];
					int n;
					if (chars >= max_chars) { done = 1; break; }
					n = fz_runetochar(tmp, c->c ? c->c : 0xFFFD);
					if (len + n + 1 >= size) { done = 1; break; }
					memcpy(buf + len, tmp, n);
					len += n;
					chars++;
					if (is_space_rune(c->c)) words_in_block++;
				}
			}
			buf[len] = 0;
			if (started && !done) {
				/* A short first block (footnote number, label) is followed by the real text. */
				if (len - block_start > 12 || words_in_block > 1) done = 1;
				else if (len > block_start && len + 1 < size) buf[len++] = ' ';
			}
		}
		while (len > 0 && (buf[len - 1] == ' ' || buf[len - 1] == '\n')) len--;
		buf[len] = 0;
	}
	fz_always(d->ctx) { fz_drop_stext_page(d->ctx, st); fz_drop_page(d->ctx, pg); }
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc < 0 ? -1 : (int)len;
}

/* Bounds of what is drawn on the page, as fractions (left, top, right, bottom), measured on a
 * small render. A blank page gives the whole page. */
int rr_content_bbox(rr_doc *d, int page, float *out)
{
	fz_page *pg = NULL;
	fz_pixmap *pix = NULL;
	fz_device *dev = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg); fz_var(pix); fz_var(dev);
	fz_try(d->ctx)
	{
		fz_rect b;
		float s;
		int iw, ih, x, y, x0 = 1 << 30, y0 = 1 << 30, x1 = -1, y1 = -1;
		unsigned char *src;
		int stride;
		pg = fz_load_page(d->ctx, d->doc, page);
		b = fz_bound_page(d->ctx, pg);
		s = 400.0f / fmaxf(b.x1 - b.x0, b.y1 - b.y0);
		iw = (int)((b.x1 - b.x0) * s + 0.5f); if (iw < 1) iw = 1;
		ih = (int)((b.y1 - b.y0) * s + 0.5f); if (ih < 1) ih = 1;
		pix = fz_new_pixmap(d->ctx, fz_device_gray(d->ctx), iw, ih, NULL, 0);
		fz_clear_pixmap_with_value(d->ctx, pix, 255);
		dev = fz_new_draw_device(d->ctx, fz_concat(fz_translate(-b.x0, -b.y0), fz_scale((float)iw / (b.x1 - b.x0), (float)ih / (b.y1 - b.y0))), pix);
		fz_run_page(d->ctx, pg, dev, fz_identity, NULL);
		fz_close_device(d->ctx, dev);
		src = fz_pixmap_samples(d->ctx, pix);
		stride = fz_pixmap_stride(d->ctx, pix);
		for (y = 0; y < ih; y++)
			for (x = 0; x < iw; x++)
				if (src[(size_t)y * stride + x] < 215) {
					if (x < x0) x0 = x;
					if (x > x1) x1 = x;
					if (y < y0) y0 = y;
					if (y > y1) y1 = y;
				}
		if (x1 < 0) { out[0] = 0; out[1] = 0; out[2] = 1; out[3] = 1; }
		else {
			out[0] = (float)x0 / iw; out[1] = (float)y0 / ih;
			out[2] = (float)(x1 + 1) / iw; out[3] = (float)(y1 + 1) / ih;
		}
	}
	fz_always(d->ctx) { fz_drop_device(d->ctx, dev); fz_drop_pixmap(d->ctx, pix); fz_drop_page(d->ctx, pg); }
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

/* Draws the page region (rx0,ry0)-(rx1,ry1) (page units) at `scale` pixels per unit with its
 * top-left corner at pixel (px,py) of the w x h output (white elsewhere; px/py may be negative).
 * Nothing outside the region is drawn. */
int rr_render_region(rr_doc *d, int page, float rx0, float ry0, float rx1, float ry1, float scale,
                     float px, float py, unsigned w, unsigned h, unsigned char *out)
{
	fz_page *pg = NULL;
	fz_pixmap *pix = NULL;
	fz_device *dev = NULL;
	int rc = 0;
	d->err[0] = 0;
	fz_var(pg); fz_var(pix); fz_var(dev);
	fz_try(d->ctx)
	{
		fz_matrix m = fz_concat(fz_translate(-rx0, -ry0), fz_scale(scale, scale));
		fz_irect clip, all = fz_make_irect(0, 0, (int)w, (int)h);
		fz_rect cr;
		m = fz_concat(m, fz_translate(px, py));
		cr = fz_transform_rect(fz_make_rect(rx0, ry0, rx1, ry1), m);
		clip = fz_intersect_irect(fz_round_rect(cr), all);
		memset(out, 255, (size_t)w * h);
		if (!fz_is_empty_irect(clip)) {
			unsigned char *src;
			int stride, y;
			pg = fz_load_page(d->ctx, d->doc, page);
			pix = fz_new_pixmap(d->ctx, fz_device_gray(d->ctx), (int)w, (int)h, NULL, 0);
			fz_clear_pixmap_with_value(d->ctx, pix, 255);
			dev = fz_new_draw_device_with_bbox(d->ctx, m, pix, &clip);
			fz_run_page(d->ctx, pg, dev, fz_identity, NULL);
			fz_close_device(d->ctx, dev);
			src = fz_pixmap_samples(d->ctx, pix);
			stride = fz_pixmap_stride(d->ctx, pix);
			for (y = 0; y < (int)h; y++)
				memcpy(out + (size_t)y * w, src + (size_t)y * stride, w);
		}
	}
	fz_always(d->ctx) { fz_drop_device(d->ctx, dev); fz_drop_pixmap(d->ctx, pix); fz_drop_page(d->ctx, pg); }
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

/* Every text line of every page in reading order, for PDF reflow. */
int rr_pdf_lines(rr_doc *d, rr_line_cb cb, void *user)
{
	int rc = 0, page, n = d->pages ? d->pages : fz_count_pages(d->ctx, d->doc);
	d->err[0] = 0;
	fz_var(rc); fz_var(page);
	for (page = 0; page < n && rc == 0; page++) {
		fz_page *pg = NULL;
		fz_stext_page *st = NULL;
		fz_var(pg); fz_var(st);
		fz_try(d->ctx)
		{
			fz_rect bd;
			int block = 0;
			fz_stext_block *b;
			pg = fz_load_page(d->ctx, d->doc, page);
			bd = fz_bound_page(d->ctx, pg);
			st = fz_new_stext_page_from_page(d->ctx, pg, NULL);
			for (b = st->first_block; b; b = b->next) {
				fz_stext_line *l;
				if (b->type != FZ_STEXT_BLOCK_TEXT) continue;
				block++;
				for (l = b->u.t.first_line; l; l = l->next) {
					char text[2048];
					int len = 0, bold = 0, nch = 0;
					float size = 0;
					fz_stext_char *c;
					for (c = l->first_char; c; c = c->next) {
						if (len + 5 < (int)sizeof text) len += fz_runetochar(text + len, c->c ? c->c : 0xFFFD);
						if (c->c != ' ') { size += c->size; nch++; if (c->flags & FZ_STEXT_BOLD) bold++; }
					}
					text[len] = 0;
					if (nch == 0) continue;
					cb(user, page, block, l->bbox.x0 - bd.x0, l->bbox.y0 - bd.y0, l->bbox.x1 - bd.x0,
					   l->bbox.y1 - bd.y0, size / nch, bold * 2 > nch, text, bd.x1 - bd.x0, bd.y1 - bd.y0);
				}
			}
		}
		fz_always(d->ctx) { fz_drop_stext_page(d->ctx, st); fz_drop_page(d->ctx, pg); }
		fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	}
	return rc;
}
