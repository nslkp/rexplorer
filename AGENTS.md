# AGENTS.md — Rexplorer

Ce document définit la vision, l'architecture et les règles de développement du dépôt **Rexplorer** pour toutes les sessions de code.

---

## 1. Vision & périmètre

**Rexplorer** — *"A better Windows shell."*

Remplacement moderne, léger et modulaire de l'interface utilisateur de Windows (`explorer.exe`, `SystemSettings.exe`, `control.exe`, `Taskmgr.exe` et OOBE) accompagné d'une refonte complète en `user-mode` des fenêtres (`dwm.exe`) et de l'écran de connexion (`LogonUI.exe`), **sans toucher au noyau Windows (`ntoskrnl.exe`), sans driver noyau ni BYOVD**, afin de préserver une compatibilité totale avec les jeux, drivers et applications existantes.

- **Expérience d'installation** : transformation d'un Windows déjà installé (pas de réinstallation d'OS type AtlasOS), installation du service `rexplorer-svc` via UAC, suivie d'un écran *Welcome* façon macOS au redémarrage.
- **Service `SYSTEM` & injection `user-mode` (`rexplorer-svc`)** : service Windows en arrière-plan (`NT AUTHORITY\SYSTEM`) gérant l'injection propre de DLLs `user-mode` (`cdylib`) dans `dwm.exe` et `LogonUI.exe`, avec garde-fou anti-crash et vérification des symboles/offsets (désactivation silencieuse avec retour à l'UI Windows par défaut en cas de crash ou après une mise à jour Windows).
- **Refonte complète des fenêtres Windows (`rexplorer-dwm`)** : au-delà des APIs `DwmSetWindowAttribute`, DLL `cdylib` injectée dans `dwm.exe` pour hooker le rendu et personnaliser de A à Z les fenêtres tierces (bordures, coins, ombres, boutons fermer/agrandir/réduire et flou *liquid glass*).
- **Refonte complète de l'écran de connexion (`rexplorer-logon`)** : conservation intégrale de la sécurité et de l'isolation de `Winlogon` / `LogonUI.exe` (zéro AutoLogon, zéro faux lockscreen par-dessus une session ouverte) ; DLL `cdylib` injectée dans `LogonUI.exe` pour modifier directement son arbre visuel XAML/WinRT en mémoire (barre de mot de passe, horloge, date, fond et boutons *liquid glass*).
- **Menus contextuels (clic droit)** : remplacement du menu contextuel Windows par un menu moderne, léger et *liquid glass*, avec fallback propre vers le menu Windows classique en cas de désactivation ou via `--restore`.
- **Gestionnaire des tâches custom (`rexplorer-taskmgr`)** : binaire dédié (monitoring CPU, RAM, GPU, disque, réseau, gestion kill/suspendre des processus, graphiques temps réel minimalistes *liquid glass*). Remplacement propre **sans modifier `Taskmgr.exe`**, via **IFEO** (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe`, valeur `Debugger` → `rexplorer-taskmgr.exe`), interceptant automatiquement `Ctrl+Shift+Échap`, `Ctrl+Alt+Supp → Gestionnaire des tâches` et `taskmgr`.
- **Sécurité, réversibilité & validation VM** : toute modification système (registre, debloat, `Winlogon\Shell`, IFEO `taskmgr.exe`, service `rexplorer-svc`, DLLs `dwm.exe` / `LogonUI.exe`, menus contextuels) doit être sauvegardée et réversible (point de restauration Windows + `--restore` qui désinscrit `rexplorer-svc`, décharge/retire les DLLs, supprime la valeur IFEO `Debugger` de `taskmgr.exe` et restaure `dwm.exe`, `LogonUI.exe`, `Taskmgr.exe` et `explorer.exe` + fallback automatique vers `explorer.exe` en cas de crash). Tout travail touchant à l'injection dans `dwm.exe` ou `LogonUI.exe` doit obligatoirement être testé en VM avant déploiement sur la machine principale.
- **Licence** : PolyForm Noncommercial 1.0.0 ([LICENSE](LICENSE)).

---

## 2. Direction artistique & UI

- **Esthétique** : inspirée de macOS — ultra propre, minimaliste, industrielle et native.
- **Liquid Glass** : flou d'arrière-plan natif via DWM (`DwmSetWindowAttribute`) combiné à des shaders WGSL custom sous `wgpu` (transparence, réfraction, reflets spéculaires sur les bords).
- **Cohérence système** : les fenêtres tierces (`dwm.exe` via `rexplorer-dwm`), l'écran de connexion (`LogonUI.exe` via `rexplorer-logon`) et les menus contextuels (clic droit) suivent le même langage visuel *liquid glass* (translucidité, typographie nette, espacements maîtrisés, raccourcis clavier lisibles).
- **Interdits visuels** : zéro design SaaS générique, zéro dégradé violet cliché, zéro surcharge visuelle.
- **Framework UI** : **Iced** (`wgpu`), stylé à 100 % par `rexplorer-ui`. Ne pas reproduire le look de COSMIC / Pop!_OS.

---

## 3. Architecture du workspace Cargo (10 crates)

| Crate | Type | Rôle |
| --- | --- | --- |
| `crates/rexplorer-core` | `lib` | Moteur bas-niveau : Win32/COM, DWM & thèmes de bordures (`window_frames` / `dwm_theme`), hooks de fenêtres, interception/actions des menus contextuels, registre, backup/restore, config, logs (`tracing`) et IPC (`interprocess`). |
| `crates/rexplorer-ui` | `lib` | Design System partagé : thème Iced custom, tokens, widgets réutilisables (dont le menu contextuel *liquid glass*) et shaders WGSL liquid glass. |
| `crates/rexplorer-svc` | `bin` | Service Windows `NT AUTHORITY\SYSTEM` (`rexplorer-svc.exe`, 100 % `user-mode`) : gestion et injection sécurisée des DLLs dans `dwm.exe` et `LogonUI.exe`, garde-fou anti-crash et détection des symboles/offsets. |
| `crates/rexplorer-dwm` | `cdylib` | DLL `user-mode` injectée dans `dwm.exe` : hooks de rendu DWM pour personnaliser de A à Z les fenêtres tierces (bordures, coins, ombres, boutons fermer/agrandir/réduire, flou *liquid glass*). |
| `crates/rexplorer-logon` | `cdylib` | DLL `user-mode` injectée dans `LogonUI.exe` : modification en mémoire de l'arbre visuel XAML/WinRT (mot de passe, horloge, date, fond, boutons *liquid glass*) en préservant l'isolation `Winlogon`. |
| `crates/rexplorer-shell` | `bin` | Shell bureau : barre supérieure, dock, systray, centre de contrôle, Alt+Tab, raccourcis / Spotlight et menus contextuels bureau/système. |
| `crates/rexplorer-files` | `bin` | Explorateur de fichiers : navigation, onglets, Quick Look, Corbeille native et menu contextuel fichiers/dossiers. |
| `crates/rexplorer-settings` | `bin` | Paramètres unifiés : remplace `SystemSettings.exe` et `control.exe`, réglages `rexplorer-svc` / DWM / `LogonUI` / menus contextuels / `taskmgr`, inclut le rollback vers Windows. |
| `crates/rexplorer-setup` | `bin` | Installeur : OOBE, point de restauration, debloat, inscription du service `rexplorer-svc`, remplacement de `Winlogon\Shell`, redirection IFEO `taskmgr.exe` et rollback complet `--restore`. |
| `crates/rexplorer-taskmgr` | `bin` | Gestionnaire des tâches custom *liquid glass* : monitoring temps réel (CPU, RAM, GPU, disque, réseau), gestion des processus (kill/suspendre) et graphiques minimalistes, remplaçant `Taskmgr.exe` via IFEO sans modifier le binaire système. |

---

## 4. Règles de développement obligatoires

1. **Séparation stricte des responsabilités** : aucun appel Win32, COM, DWM ou registre direct dans les crates UI ou applicatifs ; tout passe par `rexplorer-core`, et toute logique service/injection/hooks mémoire (`user-mode` uniquement, sans driver noyau ni BYOVD) est strictement confinée dans `rexplorer-svc`, `rexplorer-dwm` et `rexplorer-logon`.
2. **Dépendances centralisées** : déclarer toutes les versions et features communes dans `[workspace.dependencies]` du `Cargo.toml` racine et les consommer via `<crate>.workspace = true`.
3. **Thread UI strictement non bloquant** : toute opération I/O, système, Win32 bloquante ou surveillance disque s'exécute hors du thread UI (`tokio` + canaux `crossbeam-channel`).
4. **Surface minimale de `windows`** : n'activer que les `features` strictement nécessaires de la crate `windows` afin de maîtriser les temps de compilation et la taille des artefacts.
5. **Code réel, minimal et vérifié** : pas de code factice ni de sur-ingénierie. Chaque changement doit compiler proprement (`cargo check --workspace`) et respecter les lints du workspace (`[lints] workspace = true`).
6. **Sécurité système, garde-fous & rollback systématique** :
   - Ne jamais modifier un fichier critique Windows (notamment `Taskmgr.exe`), une clé registre système, `Winlogon\Shell`, l'entrée IFEO `taskmgr.exe`, le service `rexplorer-svc`, les DLLs `dwm.exe`/`LogonUI.exe` ou les menus contextuels sans implémenter simultanément leur sauvegarde, leur restauration complète (`--restore` : désinscription de `rexplorer-svc`, déchargement/retrait des DLLs, suppression de la valeur IFEO `Debugger` de `taskmgr.exe`, retour de `dwm.exe`, `LogonUI.exe`, `Taskmgr.exe` et `explorer.exe` à l'état d'origine) et un fallback silencieux en cas de crash ou de symbole/offset introuvable après une mise à jour Windows.
   - **Isolation `LogonUI` préservée** : ne jamais contourner l'authentification Windows (pas d'AutoLogon, pas de faux lockscreen au-dessus d'une session ouverte).
   - **Test VM obligatoire** : toute évolution touchant à l'injection dans `dwm.exe` ou `LogonUI.exe` doit obligatoirement être validée en VM avant tout déploiement sur la machine principale.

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
