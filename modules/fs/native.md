# Native pathname lookup

The Experimental `fs_native/1` declaration is offered only by
`/module/fs/root`. Its single READ operation `lookup(path) -> Rd` maps an
absolute native UTF-8 path into that filesystem grant. It is the sole
native-path entry: native CLI adapters need to resolve their process cwd
without publishing the grant root or moving native policy into coreutils.

Containment resolves `.` and `..` lexically, comparing path components.
Where the text does not match, the first directory above the path that is
the root itself (the same device and file number) counts as the root: a
path and a root may reach it through different links. The names after it
stay as they are. Outside paths are Denied, relative or
malformed UTF-8/NUL input is Invalid, and missing paths return Gone (the
existing Fs translation of host NotFound). Root lookup returns the same
root Resource. Other accepted paths use Fs's ordinary child lookup and
retain its metadata, symlink and permission behavior. Lexical containment
is not an additional symlink sandbox. Non-root Resources do not advertise
this operation.

The native CLI directory-grep facade resolves relative operands using
`std::path::absolute` in its own process, calls this operation and passes
the returned Resource path to the portable command. Absolute Resource
operands retain ordinary namespace meaning.
