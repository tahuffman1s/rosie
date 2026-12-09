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
int rr_layout(rr_doc *d, unsigned w_px, unsigned h_px, unsigned dpi, float font_pt, float margin_pt,
              float line_spacing, const char *font_path);
int rr_page_count(rr_doc *d);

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

#endif
