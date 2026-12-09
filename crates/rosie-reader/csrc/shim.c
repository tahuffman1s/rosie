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
	char css[2048];
	char err[512];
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

/* kind 0: path (magic, if given, overrides the handler choice), 1: memory,
 * 2: first entry of the zip at path whose name ends with `suffix`. */
static rr_doc *open_any(int kind, const char *path, const void *data, size_t len, const char *magic,
                        const char *suffix, char *err, size_t errlen)
{
	fz_stream *stm = NULL;
	fz_buffer *buf = NULL;
	fz_archive *zip = NULL;
	rr_doc *d = calloc(1, sizeof *d);
	if (!d) { snprintf(err, errlen, "out of memory"); return NULL; }
	d->ctx = fz_new_context(NULL, &g_lockctx, 16 << 20);
	if (!d->ctx) { snprintf(err, errlen, "cannot create MuPDF context"); free(d); return NULL; }
	fz_set_warning_callback(d->ctx, quiet, NULL);
	fz_set_error_callback(d->ctx, quiet, NULL);
	fz_var(d); fz_var(stm); fz_var(buf); fz_var(zip);
	fz_try(d->ctx)
	{
		fz_register_document_handlers(d->ctx);
		if (kind == 1) {
			buf = fz_new_buffer_from_copied_data(d->ctx, data, len);
			stm = fz_open_buffer(d->ctx, buf);
			d->doc = fz_open_document_with_stream(d->ctx, magic, stm);
		} else if (kind == 2) {
			int i, n, found = 0;
			size_t sl = strlen(suffix);
			zip = fz_open_archive(d->ctx, path);
			n = fz_count_archive_entries(d->ctx, zip);
			for (i = 0; i < n && !found; i++) {
				const char *name = fz_list_archive_entry(d->ctx, zip, i);
				size_t nl = name ? strlen(name) : 0;
				if (nl >= sl && fz_strcasecmp(name + nl - sl, suffix) == 0) {
					buf = fz_read_archive_entry(d->ctx, zip, name);
					found = 1;
				}
			}
			if (!found)
				fz_throw(d->ctx, FZ_ERROR_FORMAT, "no %s entry in archive", suffix);
			stm = fz_open_buffer(d->ctx, buf);
			d->doc = fz_open_document_with_stream(d->ctx, magic, stm);
		} else if (magic) {
			stm = fz_open_file(d->ctx, path);
			d->doc = fz_open_document_with_stream(d->ctx, magic, stm);
		} else {
			d->doc = fz_open_document(d->ctx, path);
		}
		d->reflowable = fz_is_document_reflowable(d->ctx, d->doc);
		if (!d->reflowable)
			d->pages = fz_count_pages(d->ctx, d->doc);
	}
	fz_always(d->ctx)
	{
		fz_drop_stream(d->ctx, stm);
		fz_drop_buffer(d->ctx, buf);
		fz_drop_archive(d->ctx, zip);
	}
	fz_catch(d->ctx)
	{
		snprintf(err, errlen, "%s", fz_caught_message(d->ctx));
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
	free(d);
}

int rr_is_reflowable(rr_doc *d) { return d->reflowable; }

static void css_escape_path(const char *in, char *out, size_t n)
{
	size_t j = 0;
	for (; *in && j + 3 < n; in++) {
		if (*in == '"' || *in == '\\') out[j++] = '\\';
		out[j++] = *in;
	}
	out[j] = 0;
}

int rr_layout(rr_doc *d, unsigned w_px, unsigned h_px, unsigned dpi, float font_pt, float margin_pt,
              float line_spacing, const char *font_path)
{
	char css[2048], esc[1024];
	float k = 72.0f / (float)(dpi ? dpi : 150);
	d->err[0] = 0;
	if (!d->reflowable) return 0;
	css_escape_path(font_path ? font_path : "", esc, sizeof esc);
	int n = snprintf(css, sizeof css, "@page { margin: %.2fpt } body { line-height: %.3f; }\n", margin_pt, line_spacing);
	if (font_path && *font_path)
		snprintf(css + n, sizeof css - n,
		         "@font-face { font-family: RosieFont; src: url(\"%s\"); }\n"
		         "body, p, div, span, li, td { font-family: RosieFont; }\n", esc);
	fz_try(d->ctx)
	{
		fz_set_use_document_css(d->ctx, 1);
		fz_set_user_css(d->ctx, css);
		/* MuPDF caches each parsed chapter in the store keyed only by document and
		 * chapter, so a CSS-only change (margin, spacing, font) needs the store emptied. */
		if (strcmp(css, d->css) != 0) {
			fz_empty_store(d->ctx);
			snprintf(d->css, sizeof d->css, "%s", css);
		}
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
