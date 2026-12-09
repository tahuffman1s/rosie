/* Hand-written config.h for the parts of djvulibre 3.5.x that rosie-djvu builds:
   POSIX threads, no JPEG, no iconv, no TIFF, no mmap. */
#ifndef CONFIG_H
#define CONFIG_H

#define DJVULIBRE_VERSION "3.5.28"
#define HAVE_CONFIG_H 1

#define HAVE_NAMESPACES 1
#define HAVE_TYPENAME 1
#define HAVE_MEMBER_TEMPLATES 1
#define HAVE_STDINCLUDES 1
#define HAVE_BOOL 1
#define HAVE_EXCEPTIONS 1
#define HAVE_INTEL_ATOMIC_BUILTINS 1
#define HAVE_GCCTLS 1
#define HAVE_PTHREAD 1

#define HAVE_STDINT_H 1
#define HAVE_INTTYPES_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STDDEF_H 1
#define HAVE_DIRENT_H 1
#define HAVE_SYS_TIME_H 1
#define HAVE_LONG_LONG_INT 1
#define HAVE_WCHAR_T 1
#define HAVE_WCHAR_H 1
#define HAVE_WCTYPE_H 1
#define HAVE_ISWSPACE 1
#define HAVE_MBSTATE_T 1
#define HAVE_WCRTOMB 1
#define HAVE_STRERROR 1
#define HAVE_VSNPRINTF 1
#define HAVE_GETPWUID 1
#define HAVE_SETENV 1
#define HAVE_SIGACTION 1
#define HAVE_MKSTEMP 1
#define HAVE_SCHED_YIELD 1
#define HAVE_SCHED_H 1

#define AUTOCONF 1
#if defined(__CYGWIN32__) || !defined(_WIN32)
# define UNIX 1
#endif

#define HAS_WCHAR 1
#define HAS_WCTYPE 1
#define HAS_MBSTATE 1
#define HAS_ICONV 0
#define HAS_CTRL_C_IN_ERR_MSG 1
#define HAS_MEMMAP 0

#endif
