# TODO — Rexplorer

Feuille de route de développement du workspace **Rexplorer** (*"A better Windows shell."*).

---

## Étape 1 — Fondations (`crates/rexplorer-core`)
- [x] Module `logs` : initialiser `tracing-subscriber` pour les logs en direct et dans un fichier.
- [x] Module `admin` : vérifier l'élévation administrateur + relance UAC si nécessaire.
- [x] Module `dwm` : wrapper `DwmSetWindowAttribute` (`DWM_SYSTEMBACKDROP_TYPE` + coins arrondis) pour un `HWND`.
- [x] Module `backup` / `restore` :
  - [x] Créer un point de restauration Windows.
  - [x] Sauvegarder `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` (et les clés de debloat) en JSON/TOML.
  - [x] Implémenter la fonction de restauration complète vers Windows par défaut.
  - [x] Sauvegarder et restaurer les paramètres de bordures/contours DWM et la configuration des menus contextuels.
  - [x] Étendre `restore` pour désinscrire proprement `rexplorer-svc`, décharger/retirer les DLLs injectées, supprimer la valeur IFEO `Debugger` de `taskmgr.exe` et restaurer `dwm.exe`, `LogonUI.exe` et `Taskmgr.exe` à l'état d'origine.
- [x] Module `config` : lecture/écriture de la config globale via `serde` / `toml` + `dirs`.
- [x] Module `window_frames` / `dwm_theme` : personnalisation des contours, bordures, coins arrondis, boutons, couleurs d'accentuation et ombres DWM (priorité aux APIs officielles `DwmSetWindowAttribute` + clés registre, architecture modulaire pour les fenêtres tierces, avec sauvegarde/restauration des valeurs par défaut).
- [x] Module `context_menu` : interception du clic droit et exécution des actions système, avec bascule / fallback propre vers le menu contextuel Windows classique.

## Étape 2 — Design System (`crates/rexplorer-ui`)
- [x] Définir les tokens visuels : palette, espacements, rayons d'arrondi, opacité du verre, typographie.
- [x] Intégrer le logo SVG nettoyé (sans métadonnées C2PA) dans les assets.
- [x] Créer les composants de base Iced réutilisables :
  - [x] Panneau / carte *liquid glass* (translucidité + bordure spéculaire + ombre douce).
  - [x] Boutons (primaire, secondaire) avec transitions/animations au survol et au clic.
  - [x] Barre de progression fluide.
  - [x] Menu contextuel *liquid glass* (translucidité, typographie nette, espacements propres, séparateurs et raccourcis clavier lisibles).
- [x] Préparer la base shader WGSL (`wgpu`) pour les effets de réfraction / flou custom.

## Étape 3 — Installeur & OOBE (`crates/rexplorer-setup`)
- [x] Fenêtre Iced sans bordures avec flou DWM natif.
- [x] Écran **Welcome** (logo Rexplorer + bouton *Commencer*).
- [x] Choix de la langue sur l'écran **Welcome** (7 langues les plus parlées : anglais, chinois, hindi, espagnol, arabe, français, bengali), détection de la langue de Windows et textes partagés dans `rexplorer-core::i18n`.
- [x] Écran **Options** (debloat Windows, point de restauration, service `rexplorer-svc`, refonte DWM `rexplorer-dwm`, écran de connexion `rexplorer-logon`, menu contextuel, remplacement IFEO de `taskmgr.exe`, installation du shell).
- [ ] Inscription / démarrage du service Windows `rexplorer-svc` en `NT AUTHORITY\SYSTEM` (admin via UAC) et déploiement des DLLs `user-mode`. *(Code écrit, verrouillé jusqu'au test en VM.)*
- [ ] Configuration IFEO pour `taskmgr.exe` (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe` → valeur `Debugger` = `rexplorer-taskmgr.exe`), sans modifier `Taskmgr.exe`. *(Code écrit, verrouillé tant que `rexplorer-taskmgr` est vide ; à tester en VM.)*
- [x] Écran **Progression / Fin** (suivi des étapes + écran *Welcome* post-redémarrage).
- [x] Ajouter les flags CLI (`clap`) :
  - [x] `--dry-run` pour tester l'UI et les animations sans modifier le système.
  - [x] `--restore` pour le rollback complet : désinscrire `rexplorer-svc`, décharger/retirer les DLLs, supprimer la valeur IFEO `Debugger` de `taskmgr.exe`, restaurer `dwm.exe`, `LogonUI.exe`, `Taskmgr.exe`, `explorer.exe` et le menu contextuel Windows classique.
- [ ] Vérifier que `cargo check --workspace` et `cargo lint` passent.

## Étape 4 — Shell bureau (`crates/rexplorer-shell`) & Injection `user-mode` (`rexplorer-svc`, `rexplorer-dwm`, `rexplorer-logon`)
*Tester d'abord le shell en parallèle de `explorer.exe` sans toucher à `Winlogon\Shell`. Tout ce qui touche à l'injection dans `dwm.exe` et `LogonUI.exe` doit obligatoirement être testé en VM avant déploiement sur la machine principale.*

### `crates/rexplorer-shell` (bin)
- [x] Barre supérieure fine ancrée via `SHAppBarMessage`.
- [x] Affichage de l'heure et du titre de la fenêtre active (`EnumWindows` / hooks dans `rexplorer-core`).
- [x] **Dock** en bas avec animations et lancement d'applis.
- [x] Centre de contrôle (Wi-Fi, volume, batterie, luminosité).
- [ ] Zone de notification (systray) : possible seulement une fois `explorer.exe` remplacé, car il reçoit seul les icônes des applications (à faire avec l'étape 6).
- [x] **Spotlight** / recherche rapide et `Alt+Tab` custom.
- [x] Menu contextuel bureau / système (clic droit) rendu via `rexplorer-ui`, avec fallback propre vers le menu Windows classique.
- [x] Menu de la fenêtre active en cliquant sur son nom dans la barre (réduire, agrandir, dock, fermer).
- [x] Test de chaque élément seul : `cargo run -p rexplorer-shell -- --only bar,dock,control,search,switcher,menu`.
- [ ] Masquage automatique du dock (`dock_auto_hide`, réglage pas encore pris en compte).

### `crates/rexplorer-svc` (bin — Service `NT AUTHORITY\SYSTEM`)
- [x] Implémenter le service Windows `rexplorer-svc.exe` (100 % `user-mode`, sans driver noyau ni BYOVD). *(Validé en VM, Windows 11 26H2.)*
- [x] Gérer l'injection propre des DLLs `rexplorer-dwm` (dans `dwm.exe`) et `rexplorer-logon` (dans `LogonUI.exe`). *(Entrée et sortie validées en VM sur les vrais processus, Windows 11 26H2.)*
- [x] Implémenter le garde-fou : en cas de crash ou de symbole/offset introuvable (ex. après une mise à jour Windows), désactiver silencieusement le hook et laisser l'UI Windows par défaut.
- [x] Exposer le pilotage IPC (activation/désactivation, déchargement propre des DLLs pour `--restore`).

### `crates/rexplorer-dwm` (cdylib — Injection `dwm.exe`)
- [x] Mettre en place la crate `cdylib` et les hooks de rendu `dwm.exe` avec vérification préalable des symboles/offsets et désactivation silencieuse en cas d'incompatibilité.
- [x] Refondre de A à Z l'apparence des fenêtres tierces : bordures, coins arrondis, ombres, boutons de fenêtre (fermer/agrandir/réduire) et flou *liquid glass*. *(Validé en VM. Les barres dessinées par les applications elles-mêmes, comme Terminal, restent inchangées.)*
- [x] Appliquer et retirer l'apparence sur les fenêtres déjà ouvertes, sans attendre qu'elles se redessinent.

### `crates/rexplorer-logon` (cdylib — Injection `LogonUI.exe`)
- [ ] Mettre en place la crate `cdylib` injectée dans `LogonUI.exe` tout en conservant la sécurité et l'isolation natives de `Winlogon` (pas d'AutoLogon ni de faux lockscreen). *(Écrit avec les fonctions publiques de XAML, sans hook de rendu ; champ et boutons validés en VM ; écran de verrouillage `LockApp.exe` et panneau réseau à confirmer.)*
- [ ] Modifier l'arbre visuel XAML/WinRT en mémoire pour restyler intégralement la barre de mot de passe, l'horloge, la date, le fond et les boutons selon le design system *liquid glass* (avec désactivation silencieuse en cas d'échec). *(Écrit et essayé sur une fausse page ; à voir en VM.)*

## Étape 5 — Applications système
### `crates/rexplorer-files`
- [ ] Navigation dossiers et gestion des disques (`sysinfo`).
- [ ] Système d'onglets multiples.
- [ ] Rafraîchissement temps réel (`notify`).
- [ ] Intégration de la Corbeille native Windows (`trash`).
- [ ] Prévisualisation rapide (**Quick Look**).
- [ ] Menu contextuel fichiers/dossiers stylé `rexplorer-ui` (actions système déléguées à `rexplorer-core`).

### `crates/rexplorer-settings`
- [ ] Remplacement unifié de `SystemSettings.exe` et `control.exe`.
- [ ] Réglages : affichage, audio, réseau, thème, service `rexplorer-svc` (refonte fenêtres `rexplorer-dwm` et écran de connexion `rexplorer-logon`), menu contextuel (avec retour au menu Windows classique), applications au démarrage.
- [ ] Bouton *Restore default Windows* branché sur `rexplorer-core::restore`.

## Étape 6 — Switch réel & Validation (VM obligatoire)
*Tout ce qui touche à l'injection dans `dwm.exe` et `LogonUI.exe` doit impérativement être validé en VM avant tout déploiement sur la machine principale.*
- [ ] Brancher le remplacement effectif de `Winlogon\Shell` et l'inscription de `rexplorer-svc` dans `rexplorer-setup`.
- [ ] Ajouter un fallback automatique vers `explorer.exe` en cas de crash de `rexplorer-shell`.
- [ ] Tester en **VM** (Hyper-V / VirtualBox) : installation complète, service `rexplorer-svc`, injection `rexplorer-dwm` (`dwm.exe`) et `rexplorer-logon` (`LogonUI.exe`), reboot et écran *Welcome*.
- [ ] Valider en **VM** le garde-fou anti-crash / symbole ou offset introuvable (retour silencieux à l'UI Windows native).
- [ ] Tester le rollback complet (`--restore`) dans la VM : désinscription propre de `rexplorer-svc`, déchargement/retrait des DLLs, suppression de la valeur IFEO `Debugger` (`taskmgr.exe`), restauration de `dwm.exe`, `LogonUI.exe`, `Taskmgr.exe`, `explorer.exe` et du menu contextuel classique.
- [ ] Build final optimisé (`cargo dist`).

## Étape 7 — Gestionnaire des tâches (`crates/rexplorer-taskmgr`)
*Développé en fin de feuille de route (après `shell`, `files`, `settings`, `svc`, `dwm` et `logon`) pour ne pas retarder la base du projet.*
- [x] Créer la crate binaire `crates/rexplorer-taskmgr` réutilisant `rexplorer-ui` (*liquid glass*) et la configuration centralisée de `rexplorer-core`.
- [ ] Monitoring temps réel (hors thread UI) : CPU, RAM, GPU, disque et réseau avec graphiques temps réel minimalistes.
- [ ] Gestion des processus : recherche/filtrage, arrêt (*kill*) et suspension/reprise des processus via `rexplorer-core`.
- [ ] Brancher le remplacement propre de `Taskmgr.exe` via IFEO (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe` → `Debugger` = `rexplorer-taskmgr.exe`) dans `rexplorer-setup` (interception de `Ctrl+Shift+Échap`, `Ctrl+Alt+Supp → Gestionnaire des tâches` et `taskmgr`, sans toucher au binaire système `Taskmgr.exe`).
- [ ] Valider le rollback (`--restore` : suppression de la valeur IFEO `Debugger` et retour instantané au Gestionnaire des tâches Windows d'origine).