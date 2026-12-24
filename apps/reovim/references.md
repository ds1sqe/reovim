# References to a place in a file

A reference names a file and a place in it. Compilers and `grep -n` print
the first two forms, and the GNU Coding Standards define all but the last:

| Form | Place | Opens |
|---|---|---|
| `a.rs:12` | a line | the cursor on the line |
| `a.rs:12:9` | a line and a column | the cursor on the character |
| `a.rs:12-14` | whole lines | the lines selected |
| `a.rs:12.9-14` | columns 9 to 14 of line 12 | the characters selected |
| `a.rs:12.9-14.2` | a span over several lines | the characters selected |
| `a.rs:12:9-14:2` | the same, by another spelling | the characters selected |

Lines and columns count from 1 and both ends belong to the span. A column
counts bytes, as `rg --column`, `git grep --column` and `clang` do. `rustc`
counts characters and `gcc` counts screen cells, so their columns are off
after a character that is not ASCII, and those of `gcc` after a tab. The
column on the editor's last row counts characters. The column after the last
character of a line is its line end, which `v$` also selects.

## Open one

- In a shell: `reovim a.rs:12-14`. Each file named has its own place:
  `reovim a.rs:12-14 b.rs:40`, then `<Esc>` and `:bn`.
- `:e a.rs:12`, `:split a.rs:12` and `:tabnew a.rs:12`.
- `gF` or `gd` on a reference in any text. `gF` looks where the editor
  stands, then beside the file you are in. `gd` looks beside the file first.
- `:goto 12-14` in the file you are in.

What tools and prose put around a reference does not matter: a message after
it, as in `a.rs:12:9: error: ...`, quotes, brackets, `rustc`'s arrow, or the
end of a sentence. A file whose whole name is what you typed always wins.

`reovim a.rs:12-14` opens in Visual mode. To select something else, press
`<Esc>` first and then `v`.

## Copy one

`<Leader>y` copies the reference of the cursor's line, or of the selection:
characters from `v`, lines from `V` or a block. The home directory is written
as `~`. `<Leader>Y` copies the selected lines too, in a fenced block, under a
reference to these lines.

Both keys run `point`. Without `-yank` it only shows the reference:

| Flag | Effect |
|---|---|
| `-col` | the cursor's column too, and the corners of a block |
| `-relative` | the path from where the editor stands |
| `-text` | the selected lines under the reference |
| `-yank` | to the clipboard and the unnamed register |
| `-host` | the host's name in front, as in `x1c:~/a.rs:12` |

`:bind <Leader>r point -yank -relative` makes a key of any combination.

To change what both keys copy, set an option. A flag still adds its part for
one call. After each key the last row shows the cursor's reference as it will
be copied:

| Key | Option | Same as |
|---|---|---|
| `<Leader>trh` | `pointhost` | `-host` |
| `<Leader>trr` | `pointrelative` | `-relative` |
| `<Leader>trt` | `pointtext` | `-text`, where lines are selected |

`set pointhost` in the init file keeps it. With a host the path is written
from `~` or `/`, whatever `pointrelative` says.

## Between hosts

`x1c:~/a.rs:12` is a place on the host `x1c`, as `scp` spells it: what follows
the first colon starts with `/` or `~/`. The name is the one `hostname`
prints. On that host the reference opens as if it had none. On another one
nothing is opened, and the editor says which host has the file. `:w` and the
others that write a name read it the same way: `:w x1c:~/copy.rs` writes on
`x1c` alone, and `:w ./x1c:~/copy.rs` always writes a file here.

## Open one from outside

A script or an agent can show a person a place in an editor that is already
open. This function for `sh` takes the editor and an absolute reference:

```sh
show() {
    reovim cli -c "use client.exec
exec.line (exec.at $1/fipe/exec) \"/self/vim\" \"\" \"edit \\\"$2\\\"\"" \
        > /dev/null || return
    case "$(reovim cli cat "$1/vim/point")" in
        */"${2##*/}") ;;
        *) return 1 ;;
    esac
}

show /session/1/client/1/self /home/me/a.rs:12-14
```

`edit` itself has no answer for its caller, so the function asks the editor
where it is and fails if that is not the place. Use a line or a span, since
the editor tells its line but not its column. The name must hold no quote and
no backslash. `/session/1/client/1` is the first editor: `reovim cli ls
/session` lists the others. A second editor of its own listens at
`$XDG_RUNTIME_DIR/reovim-PID.sock`, which `reovim cli --socket` takes.

The place opens in the window that has the cursor, in any mode, and changes
that are not saved stay in their buffer. A half-typed `:` line is lost, and a
missing file leaves an empty new buffer in the window. If it fails,
`reovim cli cat /session/1/client/1/self/vim/messages` says why.

To leave several places for a person to look at, open one editor for each:

```sh
tmux new-session -d -s review "reovim /home/me/a.rs:12-14"
tmux new-window -t review "reovim /home/me/b.rs:40"
```

The person runs `tmux attach -t review`, or `tmux switch-client -t review`
inside tmux, and walks the windows.
