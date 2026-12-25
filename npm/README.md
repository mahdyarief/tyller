# Tyller

A lightweight, terminal-first workspace for steering AI coding agents.

```sh
npm install -g tyller
tyller          # the app
tyller-cli      # its command line
```

The first start downloads the program for your platform from the
[GitHub release](https://github.com/mahdyarief/tyller/releases) of the same
version and checks it against the checksum in this package. Supported: Linux
(x64, arm64, glibc), macOS (x64, arm64), Windows (x64).

Linux needs WebKitGTK 4.1 and GTK 3 (`libwebkit2gtk-4.1-0 libgtk-3-0` on
Debian and Ubuntu, `webkit2gtk4.1 gtk3` on Fedora), also for
`tyller --remote-serve`. Update with `npm install -g tyller@latest`.

Based on Terax by crynta (Apache 2.0).
