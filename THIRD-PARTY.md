# Mentions de tiers

Siphon contient le travail d'autres auteurs. Ce fichier dit quoi, sous quelle
licence, et où trouver le code source correspondant.

## aria2 — moteur de téléchargement

| | |
|---|---|
| Version | 1.37.0 |
| Auteur | Tatsuhiro Tsujikawa et les contributeurs d'aria2 |
| Licence | GNU GPL, version 2 |
| Texte de la licence | [`licenses/aria2-COPYING.txt`](licenses/aria2-COPYING.txt) |
| Code source | <https://github.com/aria2/aria2/releases/tag/release-1.37.0> |
| Source livrée | `licenses/source/aria2-1.37.0.tar.bz2` (2,4 Mo, sha256 `a75c8534…b8b20efa`) |
| Binaire livré | `src-tauri/binaries/aria2c-aarch64-apple-darwin` (macOS), `src-tauri/binaries/aria2c-x86_64-pc-windows-msvc.exe` (Windows) |

Siphon lance `aria2c` comme un programme séparé et lui parle par son interface
RPC. Il ne le lie pas. Le code de Siphon n'est donc pas couvert par la GPL ;
l'ensemble forme une simple réunion de deux programmes.

La GPL version 2 demande que le code source accompagne le binaire distribué.
C'est le cas : l'archive source exacte, `aria2-1.37.0.tar.bz2`, est livrée avec
l'application, dans `licenses/source/`. Elle est identique à celle publiée à
l'adresse ci-dessus, et son fichier `COPYING` est celui de
`licenses/aria2-COPYING.txt`.

L'archive contient tout ce qu'il faut pour reconstruire le binaire : les
sources, les scripts `configure` et les fichiers de compilation.

### Binaire macOS

Le binaire macOS est compilé depuis l'archive source officielle
`aria2-1.37.0.tar.bz2` par le script [`scripts/build-aria2.sh`](scripts/build-aria2.sh).
Ce script télécharge l'archive, compile avec les options ci-dessous, vérifie
qu'aucune bibliothèque Homebrew n'est restée, puis copie le binaire dans
`src-tauri/binaries/`.

```sh
./configure --disable-nls --without-openssl --without-libssh2 \
  --without-libcares --without-sqlite3 --without-libxml2 --without-gnutls \
  --without-libnettle --without-libgmp --without-libgcrypt
make -j$(sysctl -n hw.ncpu)
```

Il n'utilise que les bibliothèques fournies par macOS : `zlib`, `libc++`,
`libSystem` et le chiffrement d'Apple (`AppleTLS`, via `Security.framework`).
`aria2c --version` affiche `Libraries: zlib AppleTLS`. Il ne dépend d'aucun
fichier installé par Homebrew, donc il fonctionne sur n'importe quel Mac.
L'option `--disable-nls` retire GNU gettext : aucun texte traduit n'est
embarqué.

### Binaire Windows

Le binaire Windows est le fichier publié par le projet aria2 pour cette version.
Il n'ajoute aucune bibliothèque à celles d'aria2.

## UnRAR — décompression des archives RAR

| | |
|---|---|
| Version | 7.1.0, fournie par la bibliothèque Rust `unrar_sys` 0.5.8 |
| Auteur | Alexander Roshal |
| Licence | Licence UnRAR (libre d'utilisation, voir ci-dessous) |
| Texte de la licence | [`licenses/unrar-license.txt`](licenses/unrar-license.txt) |
| Code source | <https://github.com/muja/unrar.rs> (crate `unrar_sys` 0.5.8, source UnRAR 7.1.0 dans `vendor/unrar`) |

Siphon utilise UnRAR pour ouvrir les archives `.rar` téléchargées. UnRAR sert
uniquement à lire et extraire les archives ; il ne crée pas d'archive RAR.

La licence UnRAR demande que ce texte figure dans la documentation :

> UnRAR source code may be used in any software to handle RAR archives
> without limitations free of charge, but cannot be used to develop RAR
> (WinRAR) compatible archiver and to re-create RAR compression algorithm,
> which is proprietary. Distribution of modified UnRAR source code in separate
> form or as a part of other software is permitted, provided that full text of
> this paragraph, starting from "UnRAR source code" words, is included in
> license, or in documentation if license is not available, and in source code
> comments of resulting package.

## Bibliothèques Rust

Les bibliothèques Rust du projet sont publiées sous MIT ou Apache-2.0, sauf le
code UnRAR décrit ci-dessus. La liste exacte des versions utilisées est dans
`src-tauri/Cargo.lock`.

## Ce fichier est-il livré avec l'application ?

Oui. Quatre fichiers sont copiés dans l'application par `"resources"` dans
`src-tauri/tauri.conf.json` : ce fichier, le texte de la GPL, la licence UnRAR
et l'archive source.
