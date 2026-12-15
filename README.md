# Siphon

Gestionnaire de téléchargements minimaliste : Tauri v2 + React 19, moteur `aria2c` piloté en JSON-RPC.

## Télécharger

- **macOS (Apple Silicon)** : [Siphon_0.1.0_aarch64.dmg](https://github.com/traxqlf/Siphon/releases/download/v0.1.0/Siphon_0.1.0_aarch64.dmg)
- **Windows 10/11 (64 bits)** : [Siphon_0.1.0_x64_en-US.msi](https://github.com/traxqlf/Siphon/releases/download/v0.1.0/Siphon_0.1.0_x64_en-US.msi)

Le MSI installe Siphon dans le menu Démarrer et permet de l'épingler. Les fichiers de la v0.1.0 ne sont pas signés : macOS demande une confirmation et SmartScreen peut avertir. Les prochains tags sont signés automatiquement si les secrets sont configurés (voir [`SIGNING.md`](SIGNING.md)).

## Prérequis

- macOS avec Xcode Command Line Tools
- Rust stable, Node.js 20+
- `aria2c` (voir ci-dessous)

## Où placer `aria2c`

L'application le cherche dans cet ordre :

1. variable d'environnement `SIPHON_ARIA2C` (chemin complet vers le binaire),
2. **sidecar Tauri** : `src-tauri/binaries/aria2c-aarch64-apple-darwin` (ou `x86_64-apple-darwin` sur Intel).
   Ce fichier est déclaré dans `tauri.conf.json` > `bundle.externalBin`. Tauri le copie à côté du
   binaire de l'application (dossier `Contents/MacOS/` de l'app empaquetée, `src-tauri/target/debug/`
   en développement) : aucune configuration supplémentaire n'est nécessaire.
3. `aria2c` du `PATH` (`brew install aria2`).

Un binaire statique est déjà présent dans `src-tauri/binaries/` (aria2 1.37.0, arm64, compilé
depuis la source officielle par `scripts/build-aria2.sh`) : il n'utilise que les bibliothèques de
macOS, donc le projet fonctionne immédiatement sur n'importe quel Mac.

### Windows 11

Le sidecar Windows est déjà là : `src-tauri/binaries/aria2c-x86_64-pc-windows-msvc.exe`
(aria2 1.37.0, build win-64bit). Tauri copie ce fichier à côté de `Siphon.exe` au build.

```powershell
npm install
npx tauri build        # produit un .msi et un .exe d'installation
```

Il faut Rust avec la cible MSVC, Node.js 20+ et les Build Tools Visual Studio. WebView2 est déjà
installé sur Windows 11. `bundle.targets = "all"` laisse chaque système produire ses propres
formats.

Sous Windows : fermer la fenêtre masque Siphon (les téléchargements continuent), l'icône de la
zone de notification rouvre la fenêtre et sert de bouton « Quitter ». Le processus `aria2c`
ne montre aucune console, et la fermeture de l'app lui demande de s'arrêter proprement
(`aria2.shutdown`) : la progression est donc mieux conservée que sous macOS.

Pour reconstruire ce binaire :

```bash
scripts/build-aria2.sh          # aria2 1.37.0, architecture du Mac courant
```

Le script télécharge l'archive source officielle, compile sans dépendance Homebrew et copie le
binaire dans `src-tauri/binaries/`. Voir `THIRD-PARTY.md` pour les options de compilation.

## Lancer le projet

```bash
npm install
npm run app          # équivaut à `tauri dev`
```

Build et bundle (`.app` + `.dmg`) :

```bash
npm run build        # vérification TypeScript + build Vite
npx tauri build
```

Tests Rust (dont un aller-retour JSON-RPC réel avec le sidecar sur un serveur HTTP local) :

```bash
cd src-tauri && cargo test
```

## Fonctionnement

- Au démarrage, `aria2c` est lancé sur `127.0.0.1` avec un port libre, un `--rpc-secret` aléatoire,
  `--enable-rpc` et `--rpc-listen-all=false`. Le secret ne quitte jamais le backend.
- Un chien de garde regarde le processus toutes les 2 s. Si `aria2c` meurt tout seul, il le
  relance sur le même port avec le même secret (3 essais au maximum) et rend la file au nouveau
  processus : les transferts repartent sans clic. Le compteur revient à zéro après une minute
  de marche normale.
- Le processus enfant reçoit `SIGTERM` sur `RunEvent::Exit` (puis `SIGKILL` s'il ne sort pas),
  donc il ne survit jamais à l'application. La sortie coupe aussi le chien de garde.
- Le client JSON-RPC (`src-tauri/src/aria2/client.rs`) utilise `system.multicall` : un seul appel HTTP
  par rafraîchissement de la file.
- Fermer la fenêtre masque l'application : les téléchargements continuent, et un clic sur l'icône
  du Dock ramène la fenêtre. Quitter (Cmd+Q) arrête le moteur.
- Le presse-papiers est lu par un thread dédié (`src-tauri/src/clipboard.rs`) toutes les 350 ms
  quand l'écoute est active. Les doublons sont ignorés et les liens sont émis via
  l'événement `links-captured`.
- Les paramètres (dossier de destination, écoute du presse-papiers) sont persistés dans
  `~/Library/Application Support/com.siphon.app/settings.json`. Le journal du moteur est dans
  `aria2.log`, même dossier.
- La file d'attente et l'historique sont écrits dans `queue.json` (même dossier) à chaque
  changement. Au démarrage, les transferts inachevés sont rendus à aria2c avec `continue=true`
  (reprise depuis le fichier partiel), et les transferts terminés ou en échec restent affichés.
- Un transfert en échec a un bouton « Réessayer » : la même URL repart dans la file.

### Plugins de résolution

`src-tauri/src/resolver.rs` définit le trait `LinkResolver` (`id`, `can_handle`, `resolve`) et un
`ResolverRegistry`. `DirectLinkResolver` renvoie l'URL telle quelle. Pour brancher `yt-dlp` ou un
débrideur, ajoutez une implémentation puis enregistrez-la avec
`ResolverRegistry::register(Box::new(MonResolver))` : la file d'attente et le client RPC ne changent
pas.

## Structure

```
src/                     interface React (Collecteur / Téléchargements)
  components/            Header, Tabs, Collector, Downloads, AddUrlDialog, ui
  lib/                   api.ts (IPC typée), format.ts, types.ts
src-tauri/src/
  aria2/daemon.rs        lancement et supervision de aria2c
  aria2/client.rs        client JSON-RPC (+ test d'intégration réel)
  clipboard.rs           thread de surveillance du presse-papiers
  resolver.rs            trait LinkResolver et registre
  commands.rs            commandes Tauri (dont retry_download)
  state.rs               état partagé, settings, persistance de la file
  lib.rs                 assemblage Tauri et arrêt propre
```

## Licence

Siphon est distribué sous licence MIT. Voir [`LICENSE`](LICENSE).

Les licences des composants tiers (`aria2c`, UnRAR, bibliothèques Rust) sont décrites dans
[`THIRD-PARTY.md`](THIRD-PARTY.md) et le dossier `licenses/`.
