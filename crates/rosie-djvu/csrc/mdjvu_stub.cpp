// Stubs for the minidjvu matcher that tools/jb2tune.cpp references; only linked into the
// host-side cjb2 used by the tests (lossless mode never calls them).
#include <cstdlib>
struct MinidjvuMatcherOptions;
struct MinidjvuPattern;
MinidjvuMatcherOptions *mdjvu_matcher_options_create() { std::abort(); }
void mdjvu_set_aggression(MinidjvuMatcherOptions *, int) { std::abort(); }
MinidjvuPattern *mdjvu_pattern_create_from_array(unsigned char **, int, int) { std::abort(); }
void mdjvu_classify_patterns(MinidjvuPattern **, int *, int, int, MinidjvuMatcherOptions *) { std::abort(); }
void mdjvu_pattern_destroy(MinidjvuPattern *) { std::abort(); }
void mdjvu_matcher_options_destroy(MinidjvuMatcherOptions *) { std::abort(); }
