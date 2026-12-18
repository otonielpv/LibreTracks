# Notas de las tiendas por version

Una carpeta por version (`store-notes/<version>/`), que lee el workflow
**Store Submit** (`.github/workflows/store-submit.yml`):

- `play-release-notes.txt`: bloques `<es-ES>...</es-ES>` y `<en-US>...</en-US>`, 500 caracteres cada uno.
- `appstore-es.txt` y `appstore-en.txt`: "What's New", hasta 4000 caracteres.

Se versionan para que la CI las pueda leer. Ver `docs/RELEASE_PROCESS.md`, paso 14.
