<div align="center">

<img src="crates/rexplorer-ui/assets/logo.svg" width="96" height="96" alt="Rexplorer logo" />

<h1>Rexplorer</h1>

<p><strong>A better Windows shell.</strong></p>

<p>
  Modern, lightweight, modular replacement for the Windows desktop interface —<br />
  built in Rust with native DWM blur and custom WGSL liquid glass shaders.
</p>

<p>
  <img src=".github/assets/badges/rust.svg" alt="Rust 2024" />
  <img src=".github/assets/badges/windows.svg" alt="Windows 10 / 11" />
  <img src=".github/assets/badges/ui.svg" alt="Iced + wgpu" />
  <a href="LICENSE"><img src=".github/assets/badges/license.svg" alt="PolyForm Noncommercial 1.0.0" /></a>
</p>

</div>

---

<table>
  <tr>
    <td width="50%" valign="top">
      <p><img src=".github/assets/icons/glass.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; <strong>Liquid Glass UI</strong></p>
      <p>Native DWM backdrop blur paired with custom <code>wgpu</code> WGSL shaders for refraction, translucency, and specular edges.</p>
    </td>
    <td width="50%" valign="top">
      <p><img src=".github/assets/icons/kernel.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; <strong>Untouched Windows Kernel</strong></p>
      <p>Replaces <code>explorer.exe</code>, <code>SystemSettings.exe</code>, <code>control.exe</code>, and OOBE without touching <code>ntoskrnl.exe</code>. Full game, driver, and app compatibility.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <p><img src=".github/assets/icons/shield.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; <strong>Reversible by Design</strong></p>
      <p>In-place setup on your existing Windows install. Backed by a restore point, automatic fallback to <code>explorer.exe</code> on crash, and CLI <code>--restore</code>.</p>
    </td>
    <td width="50%" valign="top">
      <p><img src=".github/assets/icons/bolt.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; <strong>Fast &amp; Non-Blocking</strong></p>
      <p>Modular Rust workspace keeping all Win32/COM, I/O, and filesystem watchers off the UI thread via <code>tokio</code> and <code>crossbeam-channel</code>.</p>
    </td>
  </tr>
</table>

## <img src=".github/assets/icons/core.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; Architecture

| Crate | Type | Role |
| --- | --- | --- |
| <img src=".github/assets/icons/core.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-core`](crates/rexplorer-core) | `lib` | Low-level engine: Win32/COM, DWM, window hooks, registry, config, logging, IPC |
| <img src=".github/assets/icons/ui.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-ui`](crates/rexplorer-ui) | `lib` | Shared Iced design system, design tokens, custom widgets, WGSL liquid glass shaders |
| <img src=".github/assets/icons/shell.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-shell`](crates/rexplorer-shell) | `bin` | Desktop shell: top bar, dock, systray, control center, Alt+Tab, Spotlight |
| <img src=".github/assets/icons/files.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-files`](crates/rexplorer-files) | `bin` | File manager: navigation, tabs, Quick Look, native Recycle Bin |
| <img src=".github/assets/icons/settings.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-settings`](crates/rexplorer-settings) | `bin` | Unified settings (`SystemSettings.exe` &amp; `control.exe`) + Windows rollback |
| <img src=".github/assets/icons/setup.svg" width="15" height="15" align="absmiddle" alt="" />&nbsp; [`rexplorer-setup`](crates/rexplorer-setup) | `bin` | In-place installer, OOBE, restore point, debloat, `Winlogon\Shell`, `--restore` |

## <img src=".github/assets/icons/setup.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; Install

<a href="https://github.com/nslkp/rexplorer/releases/latest">
  <img src=".github/assets/badges/download.svg" alt="Download Latest Installer" />
</a>

Run the installer directly on Windows 10/11 — no OS reinstall required. To revert back to the default Windows shell at any time, run `rexplorer-setup --restore`.

## <img src=".github/assets/icons/terminal.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; Build from Source

**Requirements:** Windows 10/11 (`x86_64-pc-windows-msvc`), Rust `stable` (edition 2024), [`sccache`](https://github.com/mozilla/sccache), and LLVM `lld-link` (configured in [`.cargo/config.toml`](.cargo/config.toml)).

```powershell
git clone https://github.com/nslkp/rexplorer.git
cd rexplorer

cargo cw      # check entire workspace & targets
cargo lint    # strict clippy (-D warnings)
cargo dist    # optimized distribution build
```

## <img src=".github/assets/icons/license.svg" width="18" height="18" align="absmiddle" alt="" />&nbsp; Status & License

Rexplorer is in active early development. Architecture guidelines and development rules are documented in [AGENTS.md](AGENTS.md).

Licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
