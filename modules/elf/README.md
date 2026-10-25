# Read-only ELF view contract

The Experimental declarations live in [api/src/lib.rs](api/src/lib.rs).
The view uses [source_view.open](../text/api/source-view.md) at
`/module/elf/open` over a byte Buffer. That owner defines lease, mounting,
closing and invalidation. This crate implements a portable checked parser
and provider without a parser-library dependency.

The root `/module/elf/<view>` has READ and CONTAINER rights and the READ
`elf/1` API. Its READ children are `source`, `header`, `sections`, `symbols`.
`source` is an Rd pointer; the other children are human-readable text of
the same data exposed by the typed API. They escape nonprintable and
non-UTF-8 name bytes. Each child requires a live root lease and becomes
Gone when the last root reader closes. There is no edit, History mutation
or publish API on the view or its children.

## Header and identity

Support ELF32 and ELF64, little and big endian, format version 1. Normalize
integer values to the declared u32/u64 fields. Preserve the exact sixteen
identification bytes and raw numeric kinds, machine values and flags,
including unknown processor-specific values. All returned records belong
to one coherent source History revision, not a view generation.

`header` returns that revision, source length and file-header values.
`kind` is e_type; `program_at`/`sections_at` are file offsets.
`header_size`, `program_size`, `section_size` are the declared entry sizes.
Resolve extended program/section counts and the section-name-table index
through section zero. Zero sections is valid when the file has no section
table. The meanings follow the [ELF header specification](https://gabi.xinuos.com/elf/02-eheader.html).

## Sections and symbols

`sections(Page)` pages the section table by zero-based index. A section
record retains its index, raw name bytes, type, flags, address, file offset
`at`, size `len`, link, info, alignment and entry size. `SHT_NOBITS` length
is logical size and is never a file-byte range. Preserve section order;
names are not identities. See the [section specification](https://gabi.xinuos.com/elf/03-sheader.html).

`symbols(SymbolPage)` selects one section index in `table`. Its section
type must be `SHT_SYMTAB` or `SHT_DYNSYM`, discoverable through sections.
Symbol identity is `(table, index)`; duplicate names remain distinct.
Preserve raw `info` and `other`, value and size, without interpreting
processor-specific bits. Name bytes come from the linked string table;
there is no UTF-8 requirement or name-based registry. Returned names omit
the terminating NUL.

`raw_section` preserves st_shndx, widened to u32. `section` is the resolved
index when raw_section is `SHN_XINDEX`, using the associated
`SHT_SYMTAB_SHNDX` table; otherwise it preserves the raw section reference.
Keeping both distinguishes a resolved large index from reserved references
such as `SHN_ABS`, `SHN_COMMON` and `SHN_UNDEF`. See the
[symbol specification](https://gabi.xinuos.com/elf/05-symtab.html) and
[string-table specification](https://gabi.xinuos.com/elf/04-strtab.html).

## Consistency, limits and errors

Every page requires the nonzero source revision in `expected`. Zero is
`Invalid`; a different head is `Stale`. `first` is an index within the
selected table, `count` is at most 256; starting at total is an empty page,
starting past total is `Invalid`. Return up to count records through the
end; total is the full table size. A zero-count request is valid in range.
Absent tables are empty data; an explicitly selected nonexistent or wrong
symbol table is `Invalid`.

Names have a 4,096-byte limit; an encoded answer has a 1 MiB aggregate
limit, in addition to the 256-record bound. Exceeding a bound is `NoSpace`,
never a silently clipped record or name. Callers may request smaller pages.
All offset, size, table-stride and linked-index arithmetic is checked.
Validate applicable file and linked-table ranges before using them;
NOBITS has no file data range. Do not follow links outside the source.
Bad magic, truncation, unterminated names, invalid references and out-of-file
ranges are `Invalid`. Unsupported class, encoding or format version is
`Unsupported`. Underlying source unavailability and transport errors
propagate. Revision revalidation prevents mixed-head answers; persistent
churn follows the shared factory's bounded `Busy` policy.
