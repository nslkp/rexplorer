# AGENTS.md — Rexplorer

Ce document définit la vision, l'architecture et les règles de développement du dépôt **Rexplorer** pour toutes les sessions de code.

---

## 1. Vision & périmètre

**Rexplorer** — *"A better Windows shell."*

Remplacement moderne, léger et modulaire de l'interface utilisateur de Windows (`explorer.exe`, `SystemSettings.exe`, `control.exe` et OOBE), **sans toucher au noyau Windows (`ntoskrnl.exe`)** afin de préserver une compatibilité totale avec les jeux, drivers et applications existantes.

- **Expérience d'installation** : transformation d'un Windows déjà installé (pas de réinstallation d'OS type AtlasOS), suivie d'un écran *Welcome* façon macOS au redémarrage.
- **Sécurité & réversibilité** : toute modification système (registre, debloat, `Winlogon\Shell`) doit être sauvegardée et réversible (point de restauration Windows + mode CLI `--restore` + fallback automatique vers `explorer.exe` en cas de crash).
- **Licence** : PolyForm Noncommercial 1.0.0 ([LICENSE](LICENSE)).

---

## 2. Direction artistique & UI

- **Esthétique** : inspirée de macOS — ultra propre, minimaliste, industrielle et native.
- **Liquid Glass** : flou d'arrière-plan natif via DWM (`DwmSetWindowAttribute`) combiné à des shaders WGSL custom sous `wgpu` (transparence, réfraction, reflets spéculaires sur les bords).
- **Interdits visuels** : zéro design SaaS générique, zéro dégradé violet cliché, zéro surcharge visuelle.
- **Framework UI** : **Iced** (`wgpu`), stylé à 100 % par `rexplorer-ui`. Ne pas reproduire le look de COSMIC / Pop!_OS.

---

## 3. Architecture du workspace Cargo

| Crate | Type | Rôle |
| --- | --- | --- |
| `crates/rexplorer-core` | `lib` | Moteur bas-niveau : Win32/COM, DWM, hooks de fenêtres, registre, config, logs (`tracing`) et IPC (`interprocess`). |
| `crates/rexplorer-ui` | `lib` | Design System partagé : thème Iced custom, tokens, widgets réutilisables et shaders WGSL liquid glass. |
| `crates/rexplorer-shell` | `bin` | Shell bureau : barre supérieure, dock, systray, centre de contrôle, Alt+Tab, raccourcis / Spotlight. |
| `crates/rexplorer-files` | `bin` | Explorateur de fichiers : navigation, onglets, Quick Look, Corbeille native. |
| `crates/rexplorer-settings` | `bin` | Paramètres unifiés : remplace `SystemSettings.exe` et `control.exe`, inclut le rollback vers Windows. |
| `crates/rexplorer-setup` | `bin` | Installeur : OOBE, point de restauration, debloat, remplacement de `Winlogon\Shell` et mode `--restore`. |

---

## 4. Règles de développement obligatoires

1. **Séparation stricte des responsabilités** : aucun appel Win32, COM, DWM ou registre direct dans les crates UI ou applicatifs ; tout passe par des abstractions propres dans `rexplorer-core`.
2. **Dépendances centralisées** : déclarer toutes les versions et features communes dans `[workspace.dependencies]` du `Cargo.toml` racine et les consommer via `<crate>.workspace = true`.
3. **Thread UI strictement non bloquant** : toute opération I/O, système, Win32 bloquante ou surveillance disque s'exécute hors du thread UI (`tokio` + canaux `crossbeam-channel`).
4. **Surface minimale de `windows`** : n'activer que les `features` strictement nécessaires de la crate `windows` afin de maîtriser les temps de compilation et la taille des artefacts.
5. **Code réel, minimal et vérifié** : pas de code factice ni de sur-ingénierie. Chaque changement doit compiler proprement (`cargo check --workspace`) et respecter les lints du workspace (`[lints] workspace = true`).
6. **Sécurité système & rollback systématique** : ne jamais modifier un fichier critique Windows, une clé registre système ou `Winlogon\Shell` sans implémenter simultanément sa sauvegarde et sa procédure de restauration complète.

---

## 5. Conventions de build & outillage

- **Toolchain** : Rust édition `2024`, profil minimal (`clippy`, `rustfmt`) via `rust-toolchain.toml`.
- **Optimisation builds & cache** :
  - Dépendances compilées avec `opt-level = 3` et `debug = false` en `dev` ; crates locaux en `opt-level = 0` avec `debug = "line-tables-only"`.
  - Cache partagé via `sccache` et linkage rapide via `lld-link` configurés dans `.cargo/config.toml`.
  - Ne pas injecter de `RUSTFLAGS` ad hoc dans l'environnement afin d'éviter d'invalider le cache Cargo.
- **Commandes utiles** :
  - `cargo check --workspace` / `cargo cw` — vérification rapide de tout le workspace.
  - `cargo lint` — Clippy strict (`-D warnings`) sur toutes les cibles.
  - `cargo fmt --check` — vérification du formatage (`rustfmt.toml`).
  - `cargo dist` — build final optimisé (`lto = "fat"`, `panic = "abort"`, `strip = "symbols"`).
