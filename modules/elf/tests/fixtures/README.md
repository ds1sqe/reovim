# ELF fixtures

`minimal.s` is original test assembly: one four-byte function, one initialized
object, and one sixteen-byte NOBITS object. No external source or library.
The checked objects are built by installed Clang 23.1.3, without linking:

```sh
for target in i386 x86_64 powerpc powerpc64; do
    clang --target="$target-unknown-linux-gnu" -c minimal.s -o "$target.o"
done
```

These cover ELF32/ELF64 and little/big endian. The `.oracle` records preserve
numeric header, section and symbol fields from LLVM readelf 23.1.3 JSON:
`llvm-readelf -h -S -s --dyn-symbols --elf-output-style=JSON FILE`.
GNU `readelf -h -S -s -W FILE` output was also retained in the run evidence.
Numeric names and fields are compared with
the provider through public declarations; no production parser is reused
by the oracle. Names in `.oracle` use hexadecimal bytes, empty for no name.
Readelf may append dynamic version annotations to printed symbol names.
Raw names use its reported string-table link, file offset and name offset
against the source bytes; the annotations are presentation, not name bytes.
Header revision is provided by the live source Buffer, not the object file.
