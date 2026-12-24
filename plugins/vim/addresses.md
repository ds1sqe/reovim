# Line addresses

A `:` command goes over the lines its address names, read as in Neovim:

- `N`, `.`, `$`, `'x`, `/pat/`, `?pat?`, `\/`, `\?`, `\&` and `%`. Each but `%`
  may have offsets: `+N`, `-N`, `+`, `-`, or a bare `N` behind a base.
- `,` and `;` join any number of them, of which the last two count. A `;` also
  puts the cursor on the line before it.

An address alone moves the cursor to its last line.

## Not as in Neovim

These are on purpose.

| Typed | Neovim | Here |
| --- | --- | --- |
| `:%5d`, `:%+1d`, `:%%d`, `:3.d`, `:3%d`, `:2$d`, `:1,3$d` | deletes the lines of the part it can read, so all of them for `%` | nothing runs: `E488: Trailing characters: 5` |
| `:%+1w! out` | writes the whole file | nothing runs, the same way |
| `:5,2d` | asks whether to swap the two | nothing runs: `E493: Backwards range given` |

A slip in an address could empty a file without a word. So a command runs only
when all of its address is understood, and the row names the part that is not.
