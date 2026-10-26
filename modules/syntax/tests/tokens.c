/* Exercise the named maximum capture-kind bound in the actual serializer. */
#include <assert.h>
#include <dlfcn.h>
#include "../query.c"
static uint64_t read_uint(const uint8_t *p, unsigned width) {
    uint64_t value = 0;
    for (unsigned i = 0; i < width; ++i) value |= (uint64_t)p[i] << (8 * i);
    return value;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    void *library = dlopen(argv[1], RTLD_NOW);
    assert(library);
    const TSLanguage *(*entry)(void) = dlsym(library, "tree_sitter_rust");
    assert(entry);
    const TSLanguage *language = entry();
    TSParser *parser = ts_parser_new();
    assert(ts_parser_set_language(parser, language));
    char source[1501];
    for (unsigned i = 0; i < 300; ++i) memcpy(source + 5 * i, "foo;\n", 5);
    source[1500] = 0;
    TSTree *tree = ts_parser_parse_string(parser, NULL, source, 1500);
    assert(tree);
    char text[160] = "(identifier) @";
    memset(text + 14, 'a', 128);
    text[142] = 0;
    uint32_t offset;
    TSQueryError error;
    TSQuery *compiled = ts_query_new(language, text, 142, &offset, &error);
    assert(compiled);
    struct query q = {.data = compiled};
    atomic_init(&q.ready, 1);
    q.patterns = calloc(ts_query_pattern_count(compiled), sizeof *q.patterns);
    assert(q.patterns);
    struct grammar grammar = {.data = language, .highlights = &q};
    struct forest forest = {.count = 1};
    forest.trees[0].grammar = &grammar;
    forest.trees[0].tree = tree;
    struct view v = {.text = (uint8_t *)source, .len = 1500,
                     .generation = 1, .forest = &forest};
    rv_bytes answer;
    rv_reply result = query_tokens(&v, NULL, 0, v.len, &answer);
    assert(result.status == RV_OK);
    const size_t reservation = 8 + 4 + 300 * (24 + KIND_BYTES) + 1;
    assert(answer.len == reservation);
    assert(v.answer_capacity == reservation);
    assert(read_uint(answer.ptr, 8) == v.generation);
    assert(read_uint(answer.ptr + 8, 4) == 300);
    for (unsigned i = 0; i < 300; ++i) {
        const uint8_t *record = answer.ptr + 12 + i * (24 + KIND_BYTES);
        assert(read_uint(record, 8) == 5 * i);
        assert(read_uint(record + 8, 8) == 3);
        assert(read_uint(record + 16, 4) == KIND_BYTES);
        assert(!memcmp(record + 20, text + 14, KIND_BYTES));
        assert(read_uint(record + 20 + KIND_BYTES, 4) == 100);
    }
    assert(answer.ptr[reservation - 1] == 1);
    puts("128-byte kinds fill the reservation; settled byte reads back");
    free(v.answer);
    free(q.patterns);
    ts_query_delete(compiled);
    ts_tree_delete(tree);
    ts_parser_delete(parser);
    dlclose(library);
}
