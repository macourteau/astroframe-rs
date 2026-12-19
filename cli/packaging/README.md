# astroframe

`astroframe` converts astronomical image frames between FITS and XISF, and shows what they hold.

```sh
# Each .xisf goes beside its .fits.
astroframe convert *.fits --to xisf

# What is in these?
astroframe info *.fits *.xisf
```

`astroframe convert --help` and `astroframe info --help` describe every option. The exit statuses,
the JSON that `info --json` prints and the options that some frames need are described at
<https://github.com/macourteau/astroframe-rs/tree/main/cli>.

## If you unpacked an archive

The program needs nothing else from the archive, so put it in any directory of your `PATH`. The
rest is optional:

- `man/` holds the man pages. Copy them to `man/man1/` under a directory that `man` searches, such
  as `/usr/local/share/man/man1/`.
- `completions/` holds a completion script for each shell:
  - bash: save `astroframe.bash` as `~/.local/share/bash-completion/completions/astroframe`
  - zsh: put `_astroframe` in a directory of your `fpath`
  - fish: put `astroframe.fish` in `~/.config/fish/completions/`
  - PowerShell: run `_astroframe.ps1` from your `$PROFILE`

The `.deb` and `.rpm` packages put all of these in place, except the PowerShell script, which is
`/usr/share/astroframe/_astroframe.ps1`.

## Licence

`MIT OR Apache-2.0`. The texts, and those of everything linked into the program, are in `licenses/`,
which the `.deb` installs in `/usr/share/doc/astroframe/` and the `.rpm` as
`/usr/share/licenses/astroframe/`.
