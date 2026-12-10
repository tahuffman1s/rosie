#ifndef ROSIE_SHIM_H
#define ROSIE_SHIM_H
#include <stddef.h>

typedef struct rr_doc rr_doc;

/* Every function that can fail returns 0 on success (or NULL / negative), and leaves a
 * message retrievable with rr_error. rr_open writes its error to err instead. */
rr_doc *rr_open(const char *path, const char *magic, char *err, size_t errlen);
/* From memory (copied); magic is an extension such as "html" or "fb2". */
rr_doc *rr_open_mem(const unsigned char *data, size_t len, const char *magic, char *err, size_t errlen);
/* The first entry of the zip at path whose name ends in suffix (FBZ: ".fb2"). */
rr_doc *rr_open_zip_entry(const char *path, const char *suffix, const char *magic, char *err, size_t errlen);
void rr_close(rr_doc *d);
const char *rr_error(const rr_doc *d);

int rr_is_reflowable(rr_doc *d);
/* user_css: the user style sheet (fonts, margins, spacing, alignment); hyphenate: soft hyphens;
 * preset: npreset exact chapter page counts from an earlier run with these settings (or NULL, 0).
 * Lays nothing out: call rr_focus next. */
int rr_layout(rr_doc *d, unsigned w_px, unsigned h_px, unsigned dpi, float font_pt, const char *user_css,
              int hyphenate, const int *preset, int npreset);
/* The reading place (chapter, and page in it, or offset 0..1 when page_in < 0): lays that chapter
 * out, anchors the numbering there, and after a layout estimates the rest and starts counting it
 * on a thread. Returns the page, or -1. */
int rr_focus(rr_doc *d, int chapter, int page_in, double offset);
/* Before showing `page` (after a page turn, or a jump: jump = 1): lays its chapter out; returns
 * the page number to show (clamped into that chapter), or -1. */
int rr_settle(rr_doc *d, int page, int jump);
/* Lays out every chapter now (exact page numbers at once, no thread). 0, or -1. */
int rr_count_all(rr_doc *d);
/* Never start the background page counter for this document (rr_focus lays out its chapter only). */
void rr_no_counter(rr_doc *d);
/* 1 while background counting has not been taken in. */
int rr_pending(rr_doc *d);
/* Takes in finished background counts; 1 if page numbers changed (find the page again). */
int rr_refine(rr_doc *d);
/* All chapters' exact page counts (returns the chapter count), or 0 while some are estimates. */
int rr_chapter_counts(rr_doc *d, int *out, int max);
/* Used by MuPDF's html-parse.c (patched by build.rs). */
extern __thread int rr_hyph_on;
int rr_hyphenate_word(const char *in, size_t len, char *out, size_t outsz);
int rr_page_count(rr_doc *d);
/* Changes whenever page numbers change (layout, renumbering): page numbers kept from before
 * (a page rendered ahead, contents) are stale then. */
unsigned rr_numbering(rr_doc *d);

/* Renders into out (w*h bytes, grey, white background, page centered). */
int rr_render(rr_doc *d, int page, unsigned w, unsigned h, unsigned char *out);

typedef void (*rr_toc_cb)(void *user, const char *title, int level, int page);
int rr_toc(rr_doc *d, rr_toc_cb cb, void *user);

int rr_location(rr_doc *d, int page, int *chapter, int *page_in_chapter, int *chapter_pages);
/* Returns the page number, or -1. */
int rr_page_of(rr_doc *d, int chapter, double offset);

/* Writes up to max_rects (x,y,w,h as ints, 4 per rect) into rects; returns the count, or -1. */
int rr_search(rr_doc *d, int page, const char *needle, unsigned w, unsigned h, int *rects, int max_rects);

/* Returns the length written (0 if absent). */
int rr_metadata(rr_doc *d, const char *key, char *buf, size_t size);

/* One zip entry into malloc'd memory (0 ok, -1 missing); release with rr_free. */
int rr_zip_read(const char *path, const char *name, unsigned char **out, size_t *len);
void rr_free(void *p);


/* ---- Reader controls (src/view.rs) ---- */
typedef void (*rr_word_cb)(void *user, const char *text, int x, int y, int w, int h);
/* Words with boxes in pixels of a plain render at w x h. */
int rr_words(rr_doc *d, int page, unsigned w, unsigned h, rr_word_cb cb, void *user);
/* target_page is -1 for external or unresolved links; target_y is a 0..1 fraction of the target
 * page height, or -1. */
typedef void (*rr_link_cb)(void *user, int x, int y, int w, int h, const char *uri, int target_page, float target_y);
int rr_links(rr_doc *d, int page, unsigned w, unsigned h, rr_link_cb cb, void *user);
/* Text from y_frac of the page on (a footnote body); returns length or -1. */
int rr_text_from(rr_doc *d, int page, float y_frac, int max_chars, char *buf, size_t size);
int rr_page_bounds(rr_doc *d, int page, float *out4);
/* Content bounds as fractions: left, top, right, bottom. */
int rr_content_bbox(rr_doc *d, int page, float *out4);
int rr_render_region(rr_doc *d, int page, float rx0, float ry0, float rx1, float ry1, float scale,
                     float px, float py, unsigned w, unsigned h, unsigned char *out);
typedef void (*rr_line_cb)(void *user, int page, int block, float x0, float y0, float x1, float y1,
                           float size, int bold, const char *text, float page_w, float page_h);
int rr_pdf_lines(rr_doc *d, rr_line_cb cb, void *user);

#endif
