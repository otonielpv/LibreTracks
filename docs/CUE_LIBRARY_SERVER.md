# Servidor de la biblioteca comunitaria de cues

Pages Functions en `apps/website/functions/api/cues/`. Plan: `docs/plans/reference-mode/05`.

## Puesta en marcha (una vez)

1. Aplicar la migración: `wrangler d1 execute <base-de-telemetria> --remote --file apps/website/migrations/0010_cue_library.sql`.
2. Crear un bucket R2 y añadirlo al proyecto de Pages como binding `CUES_BUCKET` (producción y preview).
3. Secreto `CUES_ADMIN_TOKEN` (15 caracteres o más). Opcional: `CUES_REPORT_THRESHOLD` (por defecto 5).

## Endpoints

| Ruta | Qué hace |
|---|---|
| `GET /api/cues/list?q=&tag=&lang=&page=` | Packs publicados, 30 por página, caché 60 s |
| `GET /api/cues/pack/:id` | El `.ltcues` tal cual (solo publicados) |
| `POST /api/cues/upload` | `{token, metadata, pack}`; publica al instante si pasa los filtros |
| `POST /api/cues/report` | `{token, packId}`; 5 instalaciones distintas suspenden el pack |
| `GET/POST /api/cues/admin` | Moderación con `CUES_ADMIN_TOKEN` |

`token` es el token diario anónimo de la telemetría (64 hex). Se guarda solo su hash.
Errores: `{error, message}` con códigos estables (`license_required`, `too_large`,
`link_not_allowed`, `blocked_word`, `forbidden_action`, `rate_limited`...), pensados para traducirse en la app.

## Límites

Pack ≤ 256 KB, ≤ 200 cues y reglas, 3 subidas y 20 denuncias por día e instalación,
nombre ≤ 60, descripción ≤ 500, autor ≤ 40, ≤ 8 etiquetas de ≤ 24. Licencia obligatoria (`CC0` o `CC-BY-4.0`).
Las palabras bloqueadas están en `blocked-words.json` (se editan sin publicar la app).

## Moderación

`CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs list --status suspended`, `restore <id>`, `remove <id>`, `approve <id>`, `prequeue on|off`.

## Pruebas

`npm run test:functions -w @libretracks/website` (validador y endpoints con D1 simulado sobre `node:sqlite`).
No se ha probado contra Cloudflare real: falta `wrangler pages dev` y desplegar.

## Límite conocido

El token es diario, así que una misma instalación que denuncia el mismo pack en días distintos cuenta como instalaciones distintas.
