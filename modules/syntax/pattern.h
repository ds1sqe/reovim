#ifndef SYNTAX_PATTERN_H
#define SYNTAX_PATTERN_H

/* Private byte-pattern subset used by the pinned highlight predicates. */
enum { PATTERN_ATOMS = 128 };
struct atom { unsigned char bytes[32]; char repeat; };
struct pattern {
    struct atom atoms[PATTERN_ATOMS];
    unsigned count;
    int start, end, re2c, html_section, lua_arguments;
};
int pattern_compile(struct pattern *, const char *, int);
int pattern_find(const struct pattern *, const unsigned char *, size_t,
                 unsigned *);

#endif
