<p align="center"><img src="assets/hull-256.png" width="96" alt="Hull's logo"></p>

<h1 align="center">Hull, my fork</h1>

This is a fork of [Hull](https://github.com/vyeos/hull) by [vyeos](https://github.com/vyeos), a new shell for Windows 11
written in Rust: a dock, a top bar, one search box, a control centre and notifications in place of the taskbar and Start.
I customized it to work with my habits in macOS and [Omarchy](https://omarchy.org). For the original app, what it does and
how to install it, go to the [original repository](https://github.com/vyeos/hull).

From macOS come a Task View that spreads the windows out as Mission Control does, screen corners that open it, an app
switcher like <kbd>Cmd</kbd> <kbd>Tab</kbd> that spans every desktop, a quick look at a file with <kbd>Space</kbd>, and a
dock that slides in and out smoothly. From Omarchy comes a second set of keys, chosen at welcome or in Settings >
Shortcuts: desktops by number, windows swapped and resized by key, tiling that moves only the windows you join, and keys
that open an app or a site.
[The guide](docs/GUIDE.md) describes all of it, and the [release notes](docs/releases) say what changed in each version.

My builds are on [this fork's releases page](https://github.com/tistaharahap/hull/releases/latest), for Windows 11 on an x64
PC. From 3.5.1 on, **Check** and **Update automatically** in Settings > Updates and about fetch new versions from this fork,
and so does [the install script](scripts/install.ps1). Versions before that fetch the original Hull, so install 3.5.1 or later
by hand once. To build it yourself, see [CONTRIBUTING.md](CONTRIBUTING.md).

Hull is [MIT licensed](LICENSE), and the credit for it goes to vyeos and the projects
[the original thanks](https://github.com/vyeos/hull#thanks). It comes with
[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono), under the SIL Open Font License (see `assets/fonts`).
