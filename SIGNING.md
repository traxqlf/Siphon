# Signature des installateurs

Les workflows GitHub Actions signent le DMG macOS et le MSI Windows à chaque tag `v*`.
Si un secret manque, le workflow échoue et ne joint pas d'installateur non signé à la release.

## macOS

Prérequis : un compte Apple Developer payant et un certificat « Developer ID Application ».

1. Exporter le certificat et sa clé privée en `.p12` depuis Keychain Access.
2. Encoder le `.p12` en base64 :

```bash
openssl base64 -A -in certificate.p12 -out certificate-base64.txt
```

3. Ajouter ces secrets dans GitHub > Settings > Secrets and variables > Actions :

| Secret | Valeur |
| --- | --- |
| `APPLE_CERTIFICATE` | Contenu de `certificate-base64.txt` |
| `APPLE_CERTIFICATE_PASSWORD` | Mot de passe choisi à l'export du `.p12` |
| `APPLE_SIGNING_IDENTITY` | Nom exact, par exemple `Developer ID Application: Ton Nom (TEAMID)` |
| `APPLE_ID` | Adresse e-mail du compte Apple Developer |
| `APPLE_PASSWORD` | Mot de passe d'application Apple, pas le mot de passe du compte |
| `APPLE_TEAM_ID` | Team ID à 10 caractères |

Le workflow signe l'application, la notarise, puis notarise et agrafe aussi le DMG.

## Windows

Prérequis : un certificat de signature de code (OV ou EV) exporté en `.pfx` avec sa clé privée.

Encoder le `.pfx` en base64 :

```bash
openssl base64 -A -in certificate.pfx -out certificate-base64.txt
```

Ajouter ces secrets :

| Secret | Valeur |
| --- | --- |
| `WINDOWS_CERTIFICATE` | Contenu de `certificate-base64.txt` |
| `WINDOWS_CERTIFICATE_PASSWORD` | Mot de passe du `.pfx` |

Le workflow importe le certificat, signe `Siphon.exe` et le MSI, puis vérifie la signature avec `signtool`.

## Test sans signature

Le lancement manuel du workflow (`workflow_dispatch`) accepte l'option `unsigned` pour tester la
construction sans certificat. Le résultat reste dans les artefacts et n'est pas joint à la release.

## Test avec certificat auto-signé

Le lancement manuel accepte aussi l'option `test_signing`. Le workflow génère alors un certificat
temporaire auto-signé, l'importe, signe le DMG ou le MSI et contrôle la signature. Aucun fichier
n'est joint à la release. Ce mode ne teste pas la notarisation Apple ni la confiance Gatekeeper,
qui exigent un vrai certificat Developer ID.
