/* Thin wrapper around MuPDF: all fz_try/fz_catch lives here, Rust sees plain functions. */
#include <mupdf/fitz.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <pthread.h>
#include <stdlib.h>
#include "shim.h"

struct rr_doc {
	fz_context *ctx;
	fz_document *doc;
	int reflowable;
	int no_job;      /* rr_no_counter(): never start the background counter */
	int pages;
	char css[8192];
	char err[512];
	/* How the document was opened, to open it again (see open_source). */
	int src_kind;
	char *src_path, *src_magic, *src_suffix;
	unsigned char *src_data;
	size_t src_len;
	int epub;
	/* Reflowable page numbering (see "Pages" below). */
	int nch;                /* chapters in the current layout; 0 before the first layout */
	int *cnt;               /* pages per chapter: exact, or an estimate */
	unsigned char *exact;   /* 1 where cnt is exact */
	int *old_cnt;           /* the previous layout's exact counts (estimates), or NULL */
	int anchor_ch, anchor_at; /* chapter anchor_ch starts at page anchor_at */
	int focused;            /* focus() ran since the last layout */
	unsigned numbering;     /* changes whenever page numbers do */
	float lw, lh, lem;
	int hyph;
	struct rr_job *job;     /* the page counter for this layout, or NULL */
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
 * 2: first entry of the zip at path whose name ends with `suffix`. Opens with any context (the
 * page counter opens its own copy on its own thread). Throws on failure. */
static fz_document *open_doc(fz_context *ctx, int kind, const char *path, const char *magic, const char *suffix,
                             const unsigned char *data, size_t len)
{
	fz_document *doc = NULL;
	fz_stream *stm = NULL;
	fz_buffer *buf = NULL;
	fz_archive *zip = NULL;
	fz_var(stm); fz_var(buf); fz_var(zip); fz_var(doc);
	fz_try(ctx)
	{
		if (kind == 1) {
			buf = fz_new_buffer_from_copied_data(ctx, data, len);
			stm = fz_open_buffer(ctx, buf);
			doc = fz_open_document_with_stream(ctx, magic, stm);
		} else if (kind == 2) {
			int i, n, found = 0;
			size_t sl = strlen(suffix);
			zip = fz_open_archive(ctx, path);
			n = fz_count_archive_entries(ctx, zip);
			for (i = 0; i < n && !found; i++) {
				const char *name = fz_list_archive_entry(ctx, zip, i);
				size_t nl = name ? strlen(name) : 0;
				if (nl >= sl && fz_strcasecmp(name + nl - sl, suffix) == 0) {
					buf = fz_read_archive_entry(ctx, zip, name);
					found = 1;
				}
			}
			if (!found)
				fz_throw(ctx, FZ_ERROR_FORMAT, "no %s entry in archive", suffix);
			stm = fz_open_buffer(ctx, buf);
			doc = fz_open_document_with_stream(ctx, magic, stm);
		} else if (magic) {
			stm = fz_open_file(ctx, path);
			doc = fz_open_document_with_stream(ctx, magic, stm);
		} else {
			doc = fz_open_document(ctx, path);
		}
	}
	fz_always(ctx)
	{
		fz_drop_stream(ctx, stm);
		fz_drop_buffer(ctx, buf);
		fz_drop_archive(ctx, zip);
	}
	fz_catch(ctx)
		fz_rethrow(ctx);
	return doc;
}

/* Opens d->doc from the source recorded in d (kept so a style change can reopen it: MuPDF
 * reads the user style sheet when it parses FB2, MOBI, HTML and TXT, not on relayout).
 * Returns 0, or -1 with the message in d->err. */
static int open_source(rr_doc *d)
{
	int rc = 0;
	fz_try(d->ctx)
	{
		d->doc = open_doc(d->ctx, d->src_kind, d->src_path, d->src_magic, d->src_suffix, d->src_data, d->src_len);
		d->reflowable = fz_is_document_reflowable(d->ctx, d->doc);
		if (!d->reflowable)
			d->pages = fz_count_pages(d->ctx, d->doc);
		else {
			char fmt[32] = "";
			fz_lookup_metadata(d->ctx, d->doc, FZ_META_FORMAT, fmt, sizeof fmt);
			d->epub = strncmp(fmt, "EPUB", 4) == 0;
		}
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
	d->ctx = fz_new_context(NULL, &g_lockctx, 64 << 20);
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

static void free_pages(rr_doc *d);

void rr_close(rr_doc *d)
{
	if (!d) return;
	free_pages(d);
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

/* ------------------------------------------------------------------------------------------
 * Pages.
 *
 * MuPDF numbers the pages of a reflowable book by laying out every chapter, so a settings change
 * used to parse and lay out the whole book before the page could be drawn. Here each chapter has
 * a page count that is either exact or an estimate. Only the chapter being read is laid out at
 * once; a page counter on its own thread (own context, own copy of the document) counts the rest,
 * nearest chapters first, and rr_refine() takes its results in one go.
 *
 * Numbering is anchored: chapter anchor_ch starts at page anchor_at, the chapters after it follow
 * forwards, the ones before it are counted backwards from it. Making a chapter exact (its count
 * changes) then never moves the anchor chapter, only those further away, so the page being read
 * keeps its number while the reader turns into a neighbour chapter. rr_refine() renumbers from
 * chapter 0 once everything is exact; the caller re-finds its page by location then.
 * ------------------------------------------------------------------------------------------ */

/* Added to MuPDF's epub-doc.c by build.rs: uncompressed size of each spine item. */
extern void rr_epub_chapter_sizes(fz_context *ctx, fz_document *doc, int *out, int n);

typedef struct rr_job {
	pthread_mutex_t mu;
	int refs;
	volatile int cancel;
	int done;               /* 1: every chapter counted (or the counter gave up: failed) */
	int failed;
	int nch, focus;
	int *res;               /* -1 until counted */
	int kind;
	char *path, *magic, *suffix, *css;
	unsigned char *data;
	size_t len;
	float w, h, em;
	int hyph;
} rr_job;

static void job_release(rr_job *j)
{
	int last;
	pthread_mutex_lock(&j->mu);
	last = --j->refs == 0;
	pthread_mutex_unlock(&j->mu);
	if (!last) return;
	pthread_mutex_destroy(&j->mu);
	free(j->res); free(j->path); free(j->magic); free(j->suffix); free(j->css); free(j->data);
	free(j);
}

static void *job_run(void *arg)
{
	rr_job *j = arg;
	fz_context *ctx = fz_new_context(NULL, &g_lockctx, 32 << 20);
	fz_document *doc = NULL;
	int ok = 0;
	if (ctx) {
		fz_set_warning_callback(ctx, quiet, NULL);
		fz_set_error_callback(ctx, quiet, NULL);
		rr_hyph_on = j->hyph;
		fz_var(doc); fz_var(ok);
		fz_try(ctx)
		{
			int k;
			fz_register_document_handlers(ctx);
			fz_set_use_document_css(ctx, 1);
			fz_set_user_css(ctx, j->css);
			doc = open_doc(ctx, j->kind, j->path, j->magic, j->suffix, j->data, j->len);
			fz_layout_document(ctx, doc, j->w, j->h, j->em);
			if (fz_count_chapters(ctx, doc) != j->nch)
				fz_throw(ctx, FZ_ERROR_GENERIC, "chapter count differs");
			/* Nearest first: focus-1, focus+1, focus-2, ... */
			for (k = 1; k < 2 * j->nch && !j->cancel; k++) {
				int ch = j->focus + ((k & 1) ? -(k + 1) / 2 : k / 2);
				int n;
				if (ch < 0 || ch >= j->nch) continue;
				pthread_mutex_lock(&j->mu);
				n = j->res[ch];
				pthread_mutex_unlock(&j->mu);
				if (n >= 0) continue;
				n = fz_count_chapter_pages(ctx, doc, ch);
				pthread_mutex_lock(&j->mu);
				j->res[ch] = n > 0 ? n : 1;
				pthread_mutex_unlock(&j->mu);
			}
			ok = !j->cancel;
		}
		fz_always(ctx)
			fz_drop_document(ctx, doc);
		fz_catch(ctx)
			ok = 0;
		fz_drop_context(ctx);
	}
	pthread_mutex_lock(&j->mu);
	j->done = 1;
	j->failed = !ok;
	pthread_mutex_unlock(&j->mu);
	job_release(j);
	return NULL;
}

static char *dup_or_null(const char *s) { return s ? strdup(s) : NULL; }

static void job_stop(rr_doc *d)
{
	if (!d->job) return;
	d->job->cancel = 1;   /* the thread finishes the chapter it is on, then quits */
	job_release(d->job);
	d->job = NULL;
}

/* Starts counting every chapter that is not exact yet, nearest to `focus` first. */
static void job_start(rr_doc *d, int focus)
{
	rr_job *j;
	pthread_t th;
	pthread_attr_t at;
	int i, missing = 0;
	job_stop(d);
	if (d->no_job) return;
	for (i = 0; i < d->nch; i++) missing += !d->exact[i];
	if (!missing) return;
	j = calloc(1, sizeof *j);
	if (!j) return;
	pthread_mutex_init(&j->mu, NULL);
	j->refs = 2;
	j->nch = d->nch;
	j->focus = focus;
	j->res = malloc(sizeof(int) * (size_t)d->nch);
	j->kind = d->src_kind;
	j->path = dup_or_null(d->src_path);
	j->magic = dup_or_null(d->src_magic);
	j->suffix = dup_or_null(d->src_suffix);
	j->css = strdup(d->css + 1);
	j->w = d->lw; j->h = d->lh; j->em = d->lem; j->hyph = d->hyph;
	if (d->src_kind == 1) {
		j->data = malloc(d->src_len ? d->src_len : 1);
		if (j->data) memcpy(j->data, d->src_data, d->src_len);
		j->len = d->src_len;
	}
	if (!j->res || !j->css || (d->src_kind == 1 && !j->data)) { j->refs = 1; job_release(j); return; }
	for (i = 0; i < d->nch; i++) j->res[i] = d->exact[i] ? d->cnt[i] : -1;
	pthread_attr_init(&at);
	/* musl's default thread stack (128 KiB) is too small for MuPDF's layout recursion. */
	pthread_attr_setstacksize(&at, 8 << 20);
	pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
	if (pthread_create(&th, &at, job_run, j) != 0) { j->refs = 1; job_release(j); j = NULL; }
	pthread_attr_destroy(&at);
	d->job = j;
}

/* Page counts the counter has already made, for chapter ch: -1 if none yet. */
static int job_peek(rr_doc *d, int ch)
{
	int n = -1;
	if (!d->job) return -1;
	pthread_mutex_lock(&d->job->mu);
	n = d->job->res[ch];
	pthread_mutex_unlock(&d->job->mu);
	return n;
}

static int chapter_start(rr_doc *d, int ch)
{
	int i, at = d->anchor_at;
	if (ch >= d->anchor_ch)
		for (i = d->anchor_ch; i < ch; i++) at += d->cnt[i];
	else
		for (i = ch; i < d->anchor_ch; i++) at -= d->cnt[i];
	return at;
}

static int total_pages(rr_doc *d)
{
	int i, n = d->anchor_at;
	for (i = d->anchor_ch; i < d->nch; i++) n += d->cnt[i];
	return n > 0 ? n : 1;
}

/* Lays chapter ch out (if it is not exact yet) to know its page count. */
static void make_exact(rr_doc *d, int ch)
{
	int n;
	if (d->exact[ch]) return;
	n = job_peek(d, ch);
	if (n < 0) n = fz_count_chapter_pages(d->ctx, d->doc, ch);
	d->cnt[ch] = n > 0 ? n : 1;
	d->exact[ch] = 1;
}

/* Page number -> chapter and page in it, in the current numbering. Pages before chapter 0's
 * first page (an estimate was too high) are its first page. */
static fz_location map_page(rr_doc *d, int page)
{
	int ch, at = chapter_start(d, 0);
	if (page < at) return fz_make_location(0, 0);
	for (ch = 0; ch < d->nch; ch++) {
		if (page < at + d->cnt[ch]) return fz_make_location(ch, page - at);
		at += d->cnt[ch];
	}
	return fz_make_location(d->nch - 1, d->cnt[d->nch - 1] - 1);
}

static int page_number(rr_doc *d, fz_location loc)
{
	int pg = loc.page;
	if (loc.chapter < 0) return -1;
	if (loc.chapter >= d->nch) return total_pages(d) - 1;
	if (pg >= d->cnt[loc.chapter]) pg = d->cnt[loc.chapter] - 1;
	if (pg < 0) pg = 0;
	pg += chapter_start(d, loc.chapter);
	return pg < 0 ? 0 : pg;
}

/* The chapter and page that page number `page` shows, with that chapter made exact. With the
 * anchor rule a chapter after the anchor keeps its first page number and one before it keeps
 * its last, so the page number stays put and is only clamped into the chapter (an estimate
 * that was too high). *page is updated to the clamped number. */
static fz_location settle_loc(rr_doc *d, int *page)
{
	fz_location loc = map_page(d, *page);
	int start;
	make_exact(d, loc.chapter);
	start = chapter_start(d, loc.chapter);
	if (*page < start) *page = start;
	if (*page >= start + d->cnt[loc.chapter]) *page = start + d->cnt[loc.chapter] - 1;
	if (*page < 0) *page = 0;
	loc.page = *page - start;
	if (loc.page < 0) loc.page = 0;
	return loc;
}

/* Loads `page` (any document); a reflowable book's chapter is laid out first. */
static fz_page *load_page(rr_doc *d, int page)
{
	fz_location loc;
	if (!d->reflowable || d->nch == 0) return fz_load_page(d->ctx, d->doc, page);
	if (fz_count_chapters(d->ctx, d->doc) < 1)
		fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "the book has no pages");
	loc = settle_loc(d, &page);
	return fz_load_chapter_page(d->ctx, d->doc, loc.chapter, loc.page);
}

static void free_pages(rr_doc *d)
{
	job_stop(d);
	free(d->cnt); free(d->exact); free(d->old_cnt);
	d->cnt = NULL; d->exact = NULL; d->old_cnt = NULL;
	d->nch = 0;
}

/* The CSS (user style sheet) comes from Rust; `hyphenate` turns on soft hyphens. `preset`
 * (n counts, one per chapter, from an earlier run with the same settings) makes every chapter
 * exact at once; pass NULL/0 if there is none. Nothing is laid out here: rr_focus() lays out the
 * chapter being read and starts counting the others. */
int rr_layout(rr_doc *d, unsigned w_px, unsigned h_px, unsigned dpi, float font_pt, const char *user_css, int hyphenate,
              const int *preset, int npreset)
{
	char key[sizeof d->css];
	float k = 72.0f / (float)(dpi ? dpi : 150);
	d->err[0] = 0;
	if (!d->reflowable) return 0;
	snprintf(key, sizeof key, "%c%s", hyphenate ? 'H' : 'h', user_css ? user_css : "");
	job_stop(d);
	fz_try(d->ctx)
	{
		int i, n, was_exact = 1;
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
				free_pages(d);
				fz_drop_document(d->ctx, d->doc);
				d->doc = NULL;
				if (open_source(d) != 0) {
					fz_throw(d->ctx, FZ_ERROR_GENERIC, "%s", d->err);
				}
			}
		}
		rr_hyph_on = hyphenate;
		d->hyph = hyphenate;
		d->lw = (float)w_px * k; d->lh = (float)h_px * k; d->lem = font_pt;
		fz_layout_document(d->ctx, d->doc, d->lw, d->lh, d->lem);
		n = fz_count_chapters(d->ctx, d->doc);
		if (n < 1) n = 1;
		/* The finished counts of this layout become the next one's estimates. */
		if (d->nch == n) {
			for (i = 0; i < n; i++) was_exact &= d->exact[i];
			if (was_exact) {
				free(d->old_cnt);
				d->old_cnt = d->cnt;
				d->cnt = NULL;
			}
		} else {
			free_pages(d);
		}
		free(d->cnt); free(d->exact);
		d->cnt = calloc((size_t)n, sizeof(int));
		d->exact = calloc((size_t)n, 1);
		if (!d->cnt || !d->exact) fz_throw(d->ctx, FZ_ERROR_SYSTEM, "out of memory");
		d->nch = n;
		for (i = 0; i < n; i++) d->cnt[i] = 1;
		if (preset && npreset == n) {
			for (i = 0; i < n; i++) { d->cnt[i] = preset[i] > 0 ? preset[i] : 1; d->exact[i] = 1; }
		} else if (n == 1) {
			make_exact(d, 0);
		}
		d->anchor_ch = 0; d->anchor_at = 0;
		d->focused = 0;
		d->numbering++;
		d->pages = total_pages(d);
	}
	fz_catch(d->ctx)
	{
		set_err(d, fz_caught_message(d->ctx));
		return -1;
	}
	return 0;
}

/* Sets the reading place after a layout or a jump: lays chapter `ch` out, makes it the anchor
 * and, the first time after a layout, estimates the other chapters and starts the counter.
 * Returns the page that holds `page_in` of `ch` (or the offset in it when page_in < 0), or -1. */
int rr_focus(rr_doc *d, int ch, int page_in, double offset)
{
	int page = -1;
	d->err[0] = 0;
	if (!d->reflowable) return page_in < 0 ? 0 : page_in;
	if (d->nch == 0) return -1;
	if (ch < 0) ch = 0;
	if (ch >= d->nch) { ch = d->nch - 1; offset = 1.0; page_in = -1; }
	fz_var(page); fz_var(ch); fz_var(page_in); fz_var(offset);
	fz_try(d->ctx)
	{
		int i, pg, start = chapter_start(d, ch);
		make_exact(d, ch);
		if (!d->focused) {
			/* Estimates: the last layout's counts scaled by how this chapter changed; on a
			 * first layout, the chapters' sizes against this one's. */
			int done = 0;
			if (d->old_cnt && d->old_cnt[ch] > 0) {
				double r = (double)d->cnt[ch] / d->old_cnt[ch];
				for (i = 0; i < d->nch; i++)
					if (!d->exact[i]) { d->cnt[i] = (int)(d->old_cnt[i] * r + 0.5); if (d->cnt[i] < 1) d->cnt[i] = 1; }
				done = 1;
			}
			/* (Sizing the chapters inflates every one of them: not for a cover.) */
			if (!done && d->epub && !d->no_job) {
				int *sz = calloc((size_t)d->nch, sizeof(int));
				if (sz) {
					rr_epub_chapter_sizes(d->ctx, d->doc, sz, d->nch);
					if (sz[ch] > 0) {
						double r = (double)d->cnt[ch] / sz[ch];
						for (i = 0; i < d->nch; i++)
							if (!d->exact[i]) { d->cnt[i] = (int)(sz[i] * r + 0.5); if (d->cnt[i] < 1) d->cnt[i] = 1; }
						done = 1;
					}
					free(sz);
				}
			}
			if (!done)
				for (i = 0; i < d->nch; i++)
					if (!d->exact[i]) d->cnt[i] = d->cnt[ch];
			/* Number from chapter 0 with these estimates. */
			d->anchor_ch = 0; d->anchor_at = 0;
			start = chapter_start(d, ch);
			d->focused = 1;
			d->numbering++;
			job_start(d, ch);
		}
		d->anchor_ch = ch;
		d->anchor_at = start;
		pg = page_in >= 0 ? page_in : (int)floor(offset * d->cnt[ch] + 1e-6);
		if (pg >= d->cnt[ch]) pg = d->cnt[ch] - 1;
		if (pg < 0) pg = 0;
		page = start + pg;
		if (page < 0) {
			/* Estimates before ch were too high: renumber from here. */
			d->anchor_at -= page;
			page = 0;
			d->numbering++;
		}
		d->pages = total_pages(d);
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); page = -1; }
	return page;
}

/* Before showing `page`: its chapter is laid out and the number clamped into it (see
 * settle_loc). `jump` (not a page turn): the numbering is anchored at that chapter first, so
 * the pages around it keep their numbers. Returns the page to show, or -1. */
int rr_settle(rr_doc *d, int page, int jump)
{
	d->err[0] = 0;
	if (!d->reflowable || d->nch == 0) return page;
	fz_var(page);
	fz_try(d->ctx)
	{
		if (jump) {
			fz_location loc = map_page(d, page);
			d->anchor_at = chapter_start(d, loc.chapter);
			d->anchor_ch = loc.chapter;
		}
		{
			int changed_from = chapter_start(d, 0);
			settle_loc(d, &page);
			int shift = 0;
			if (chapter_start(d, 0) < 0) {
				/* Chapters before the anchor are longer than estimated: number from 0 again
				 * (every page from the anchor on moves up). */
				shift = -chapter_start(d, 0);
				d->anchor_at += shift;
				page += shift;
			}
			if (shift || chapter_start(d, 0) != changed_from) d->numbering++;
		}
		d->pages = total_pages(d);
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); page = -1; }
	return page;
}

/* Lays out every chapter now (no thread): exact numbering from chapter 0, as MuPDF's own. */
int rr_count_all(rr_doc *d)
{
	int rc = 0;
	d->err[0] = 0;
	if (!d->reflowable || d->nch == 0) return 0;
	job_stop(d);
	fz_try(d->ctx)
	{
		int i;
		for (i = 0; i < d->nch; i++) make_exact(d, i);
		d->anchor_ch = 0; d->anchor_at = 0;
		d->focused = 1;
		d->numbering++;
		d->pages = total_pages(d);
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

/* For a document opened only to draw its first page (the library's cover): rr_focus then lays
 * out its chapter and nothing else is read or counted. */
void rr_no_counter(rr_doc *d) { d->no_job = 1; }

/* 1 while the counter has not been taken in by rr_refine() yet. */
int rr_pending(rr_doc *d) { return d->job != NULL; }

/* Takes the counter's results once it is done: every chapter exact, numbered from chapter 0.
 * Returns 1 if the numbering changed (the caller finds its page again by location), else 0. */
int rr_refine(rr_doc *d)
{
	int i, done, failed, changed = 0;
	if (!d->job) return 0;
	pthread_mutex_lock(&d->job->mu);
	done = d->job->done;
	failed = d->job->failed;
	if (done && !failed)
		for (i = 0; i < d->nch; i++)
			if (!d->exact[i] && d->job->res[i] > 0) {
				changed |= d->cnt[i] != d->job->res[i];
				d->cnt[i] = d->job->res[i];
				d->exact[i] = 1;
			}
	pthread_mutex_unlock(&d->job->mu);
	if (!done) return 0;
	job_stop(d);
	if (failed) {
		/* Count the rest here, as MuPDF would have. */
		fz_try(d->ctx)
			for (i = 0; i < d->nch; i++)
				if (!d->exact[i]) { int was = d->cnt[i]; make_exact(d, i); changed |= was != d->cnt[i]; }
		fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); }
	}
	changed |= chapter_start(d, 0) != 0;
	if (changed) d->numbering++;
	d->anchor_ch = 0; d->anchor_at = 0;
	d->pages = total_pages(d);
	return changed;
}

/* The exact page count of every chapter, when all are exact: returns the number of chapters
 * (and fills up to max of them), or 0 while some are estimates. */
int rr_chapter_counts(rr_doc *d, int *out, int max)
{
	int i;
	if (!d->reflowable || d->nch == 0) return 0;
	for (i = 0; i < d->nch; i++) if (!d->exact[i]) return 0;
	for (i = 0; i < d->nch && i < max; i++) out[i] = d->cnt[i];
	return d->nch;
}

unsigned rr_numbering(rr_doc *d) { return d->numbering; }

int rr_page_count(rr_doc *d) { return d->reflowable && d->nch ? total_pages(d) : d->pages; }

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
		pg = load_page(d, page);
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
	if (loc.chapter < 0 && o->uri) {
		/* A #fragment target needs its chapter laid out: until the chapter is exact, its
		 * first page stands in (resolving the file name alone lays nothing out). */
		const char *hash = strchr(o->uri, '#');
		if (hash && d->reflowable && d->nch) {
			char base[2048];
			size_t n = (size_t)(hash - o->uri);
			if (n >= sizeof base) n = sizeof base - 1;
			memcpy(base, o->uri, n);
			base[n] = 0;
			loc = fz_resolve_link(d->ctx, d->doc, base, NULL, NULL);
			if (loc.chapter >= 0 && loc.chapter < d->nch && d->exact[loc.chapter])
				loc = fz_resolve_link(d->ctx, d->doc, o->uri, NULL, NULL);
		} else
			loc = fz_resolve_link(d->ctx, d->doc, o->uri, NULL, NULL);
	}
	if (loc.chapter < 0 || loc.page < 0)
		return -1;
	if (d->reflowable && d->nch)
		return page_number(d, loc);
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
		if (d->reflowable && d->nch) {
			fz_location loc = settle_loc(d, &page);
			*chapter = loc.chapter;
			*page_in_chapter = loc.page;
			*chapter_pages = d->cnt[loc.chapter];
		} else {
			fz_location loc = fz_location_from_page_number(d->ctx, d->doc, page);
			*chapter = loc.chapter;
			*page_in_chapter = loc.page;
			*chapter_pages = fz_count_chapter_pages(d->ctx, d->doc, loc.chapter);
		}
	}
	fz_catch(d->ctx) { set_err(d, fz_caught_message(d->ctx)); rc = -1; }
	return rc;
}

/* The page at `offset` (0..1) through `chapter`, in the current numbering. Lays nothing out: in
 * a chapter that is still an estimate the page is estimated too. */
int rr_page_of(rr_doc *d, int chapter, double offset)
{
	int page = -1;
	d->err[0] = 0;
	if (d->reflowable && d->nch) {
		int n;
		if (chapter >= d->nch) { chapter = d->nch - 1; offset = 1.0; }
		if (chapter < 0) chapter = 0;
		n = d->cnt[chapter];
		return page_number(d, fz_make_location(chapter, (int)floor(offset * n + 1e-6)));
	}
	fz_var(page); fz_var(chapter); fz_var(offset);
	fz_try(d->ctx)
	{
		int chapters = fz_count_chapters(d->ctx, d->doc);
		if (chapter >= chapters) { chapter = chapters - 1; offset = 1.0; }
		if (chapter < 0) chapter = 0;
		int n = fz_count_chapter_pages(d->ctx, d->doc, chapter);
		int p = (int)floor(offset * n + 1e-6);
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
		pg = load_page(d, page);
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
		pg = load_page(d, page);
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
		pg = load_page(d, page);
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
		pg = load_page(d, page);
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
						tpage = d->reflowable && d->nch ? page_number(d, dest.loc) : fz_page_number_from_location(d->ctx, d->doc, dest.loc);
						if (tpage >= 0 && (dest.type == FZ_LINK_DEST_XYZ || dest.type == FZ_LINK_DEST_FIT_H ||
						                   dest.type == FZ_LINK_DEST_FIT_BH || dest.type == FZ_LINK_DEST_FIT_R)) {
							fz_page *tp = load_page(d, tpage);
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
		pg = load_page(d, page);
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
		pg = load_page(d, page);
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
			pg = load_page(d, page);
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
