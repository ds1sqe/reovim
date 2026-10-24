#include <stddef.h>
#include <string.h>
#include "pattern.h"

static int class_byte(unsigned char c, char kind) {
    int lower = c >= 'a' && c <= 'z', upper = c >= 'A' && c <= 'Z';
    int digit = c >= '0' && c <= '9', yes;
    char k = kind >= 'A' && kind <= 'Z' ? kind + ('a' - 'A') : kind;
    switch (k) {
    case 'a': yes = lower || upper; break;
    case 'c': yes = c < 32 || c == 127; break;
    case 'd': yes = digit; break;
    case 'g': yes = c > 32 && c < 127; break;
    case 'l': yes = lower; break;
    case 'p': yes = c > 32 && c < 127 && !lower && !upper && !digit; break;
    case 's': yes = c == ' ' || (c >= 9 && c <= 13); break;
    case 'u': yes = upper; break;
    case 'w': yes = lower || upper || digit; break;
    case 'x': yes = digit || (c >= 'a' && c <= 'f') ||
                           (c >= 'A' && c <= 'F'); break;
    case 'z': yes = c == 0; break;
    default: return -1;
    }
    return kind == k ? yes : !yes;
}

static void add(struct atom *a, unsigned char c) {
    a->bytes[c / 8] |= (unsigned char)(1u << (c % 8));
}

static int escaped(struct atom *a, unsigned char c, int lua) {
    unsigned i;
    if (lua && class_byte(0, (char)c) >= 0) {
        for (i = 0; i < 256; ++i)
            if (class_byte((unsigned char)i, (char)c))
                add(a, (unsigned char)i);
    } else {
        if ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') ||
            (c >= 'A' && c <= 'Z'))
            return 0;
        add(a, c);
    }
    return 1;
}

static const char *bracket(struct atom *a, const char *s, int lua) {
    int negate = *s == '^';
    unsigned i;
    if (negate) {
        if (!lua) return NULL;
        ++s;
    }
    if (*s == ']')
        add(a, (unsigned char)*s++);
    while (*s && *s != ']') {
        unsigned char c = (unsigned char)*s++;
        if (!lua && c >= 128) return NULL;
        if (c == (lua ? '%' : '\\')) {
            if (!*s || !escaped(a, (unsigned char)*s++, lua))
                return NULL;
        } else if (*s == '-' && s[1] && s[1] != ']') {
            unsigned char end = (unsigned char)s[1];
            if ((!lua && end >= 128) || end < c || end == (lua ? '%' : '\\'))
                return NULL;
            for (i = c; i <= end; ++i)
                add(a, (unsigned char)i);
            s += 2;
        } else {
            add(a, c);
        }
    }
    if (*s++ != ']')
        return NULL;
    if (negate)
        for (i = 0; i < sizeof a->bytes; ++i)
            a->bytes[i] ^= 255;
    return s;
}

int pattern_compile(struct pattern *p, const char *s, int lua) {
    unsigned groups = 0;
    memset(p, 0, sizeof *p);
    if (!lua && s[0] == '\\' && s[1] == 'v')
        s += 2;
    /* The only grouped Vim expression in the pinned injection closure. */
    if (!lua && !strcmp(s, "/\\*!([a-zA-Z]+:)?re2c")) {
        p->re2c = 1;
        return 1;
    }
    if (!lua && !strcmp(s,
            "^(html|section|h[0-9]|header|title|head|body)$")) {
        p->html_section = 1;
        return 1;
    }
    if (!lua && !strcmp(s, "^[^\\(]")) {
        p->lua_arguments = 1;
        return 1;
    }
    if (*s == '^') {
        p->start = 1;
        ++s;
    }
    while (*s) {
        struct atom *a;
        unsigned char c = (unsigned char)*s++;
        if (lua && c == '(') { ++groups; continue; }
        if (lua && c == ')') {
            if (!groups--)
                return 0;
            continue;
        }
        if (c == '$' && !*s) { p->end = 1; break; }
        if (p->count == PATTERN_ATOMS || strchr("^$*+?", c) ||
            (!lua && strchr("(){}|<>~&", c)))
            return 0;
        a = &p->atoms[p->count++];
        if (!lua && c != '[' && c != '\\' &&
            !(c >= 'a' && c <= 'z') && !(c >= 'A' && c <= 'Z') &&
            !(c >= '0' && c <= '9') && c != '_' && c != ' ')
            return 0;
        if (c == '[') {
            s = bracket(a, s, lua);
            if (!s)
                return 0;
        } else if (c == '.') {
            memset(a->bytes, 255, sizeof a->bytes);
            if (!lua)
                a->bytes['\n' / 8] &= ~(1u << ('\n' % 8));
        } else if (c == (lua ? '%' : '\\')) {
            if (!*s || !escaped(a, (unsigned char)*s++, lua))
                return 0;
        } else {
            add(a, c);
        }
        if (*s && (strchr("*+?", *s) || (lua && *s == '-')))
            a->repeat = *s++;
    }
    return groups == 0;
}

static void closure(const struct pattern *p, unsigned char *states) {
    unsigned j;
    for (j = 0; j < p->count; ++j)
        if (states[j] && strchr("*?-", p->atoms[j].repeat) &&
            p->atoms[j].repeat)
            states[j + 1] = 1;
}

static int re2c_find(const unsigned char *s, size_t len, unsigned *budget) {
    size_t i;
    for (i = 0; i + 3 <= len; ++i) {
        size_t at;
        if (*budget < 4) { *budget = 0; return 0; }
        *budget -= 4;
        if (memcmp(s + i, "/*!", 3)) continue;
        at = i + 3;
        if (len - at >= 4 && !memcmp(s + at, "re2c", 4)) return 1;
        while (at < len && ((s[at] >= 'a' && s[at] <= 'z') ||
                            (s[at] >= 'A' && s[at] <= 'Z'))) {
            if (!*budget) return 0;
            --*budget; ++at;
        }
        if (at > i + 3 && at < len && s[at] == ':' && len - at > 4 &&
            !memcmp(s + at + 1, "re2c", 4)) return 1;
    }
    return 0;
}

static int html_section(const unsigned char *s, size_t len, unsigned *budget) {
    static const char *names[] = {
        "html", "section", "header", "title", "head", "body"
    };
    unsigned i;
    if (*budget <= len + 1) { *budget = 0; return 0; }
    *budget -= (unsigned)len + 1;
    if (len == 2 && s[0] == 'h' && s[1] >= '0' && s[1] <= '9') return 1;
    for (i = 0; i < sizeof names / sizeof *names; ++i) {
        size_t size = strlen(names[i]);
        if (*budget <= size + 1) { *budget = 0; return 0; }
        *budget -= (unsigned)size + 1;
        if (len == size && !memcmp(s, names[i], size)) return 1;
    }
    return 0;
}

int pattern_find(const struct pattern *p, const unsigned char *s, size_t len,
                 unsigned *budget) {
    unsigned char states[PATTERN_ATOMS + 1] = {1};
    size_t i;
    if (p->re2c) return re2c_find(s, len, budget);
    if (p->html_section) return html_section(s, len, budget);
    if (p->lua_arguments) {
        if (!*budget) return 0;
        --*budget;
        return len && s[0] != '(';
    }
    for (i = 0;; ++i) {
        unsigned char next[PATTERN_ATOMS + 1] = {0};
        unsigned j;
        if (!p->start)
            states[0] = 1;
        closure(p, states);
        if (states[p->count] && (!p->end || i == len))
            return 1;
        if (i == len)
            return 0;
        if (*budget < p->count + 1) { *budget = 0; return 0; }
        *budget -= p->count + 1;
        for (j = 0; j < p->count; ++j) {
            const struct atom *a = &p->atoms[j];
            if (!states[j] || !(a->bytes[s[i] / 8] & (1u << (s[i] % 8))))
                continue;
            next[j + 1] = 1;
            if (a->repeat == '*' || a->repeat == '+' || a->repeat == '-')
                next[j] = 1;
        }
        memcpy(states, next, sizeof states);
    }
}
