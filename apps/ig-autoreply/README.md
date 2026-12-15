# ig-autoreply

Worker de Cloudflare que contesta por mensaje privado a quien comenta «LINK» en los reels de Instagram de LibreTracks (sustituye a ManyChat). Va separado de `apps/website` a propósito: Pages Functions no tiene cron triggers y un despliegue de la web no debe romper el webhook.

- `GET /webhook`: verificación de Meta.
- `POST /webhook`: valida `X-Hub-Signature-256`, responde 200 enseguida y, con `ctx.waitUntil`, envía la respuesta privada (`recipient.comment_id`) y una respuesta pública rotatoria. Solo si el DM sale bien se responde en público.
- `GET /stats` (cabecera `X-Stats-Secret`): DM enviados por reel, y estado de la renovación del token.
- `/` (y `/admin`): interfaz responsive (móvil y escritorio) protegida con `STATS_SECRET`. Lista tus publicaciones y permite fijar por reel: palabras clave (basta con que el comentario contenga una), texto del DM, respuestas públicas rotatorias (o ninguna) y activar/desactivar; más una regla por defecto y la actividad reciente. Prioridad: regla del reel > regla por defecto > textos de `src/texts.ts`. La página es pública pero vacía; todos los datos van por una API que exige la clave.
- **Flujo con botón (estilo ManyChat, por defecto):** al comentar, mensaje inicial con el botón «Obtener el enlace»; al pulsarlo (webhook `messaging_postbacks`) llega un segundo mensaje con el botón «Descarga LibreTracks». Alternativa: mensaje directo con el enlace. Todos los textos, el enlace y el tipo se editan en `/`; el editor muestra siempre el texto real que se enviará. Plan B: si Meta rechaza el botón en la respuesta privada (la doc solo lo documenta para Instagram Login), se envía el enlace en texto.
- **Comentarios sin respuesta:** el botón «Revisar todos los reels» de `/` lee los comentarios reales de cada reel (hasta 100 de primer nivel por reel) y los compara con los respondidos; marca los que la propia cuenta ya respondió en público (p. ej. ManyChat) y descarta los anteriores a una fecha de corte editable (por defecto, el primer envío del Worker). Permite responder a los pendientes si no han pasado 7 días, con confirmación.
- Cron semanal (lunes 05:17 UTC): renueva el token de larga duración y lo guarda en D1.

Textos en `src/texts.ts`. Tests: `npm install && npm test` dentro de `apps/ig-autoreply` (ya no es workspace de npm) (Meta simulado, sin red).

## Qué dice la documentación de Meta (leída el 2026-12-15) y qué es dudoso

| Tema | Documentado | Duda |
|---|---|---|
| Permisos (Instagram Login) | `instagram_business_basic` + `instagram_business_manage_comments` en la tabla de Private Replies | La tabla de Unified Login añade `instagram_manage_messages`, y el resumen de Instagram Login lista `instagram_business_manage_messages`. **Pide los tres** al generar el token; sobra uno, no falta ninguno. |
| Límites | Una respuesta privada por comentario, dentro de 7 días; 750 llamadas/hora por cuenta en reels | Con 750/h hay techo si un reel se hace viral. |
| App en Live | «Tu app debe estar publicada (Live) para recibir notificaciones» | Ninguna. |
| Revisión para tu propia cuenta | Visión general: con Standard Access basta si solo sirves cuentas tuyas | La página de webhooks dice «Advanced Access es necesario para `comments`», y la de crear app dice que hace falta App Review para datos reales. **Contradictorio:** se resuelve probando en el panel (paso 7). Advanced Access exige App Review y Business Verification. |
| Cuenta | Debe ser profesional y pública | |
| Payload | `entry[].changes[].value`: `from.id`, `text`, `media.id`; el id del comentario es `id` (Instagram Login) o `comment_id` (Unified/Facebook) | El código acepta ambos. |
| Política de privacidad | Los campos de Business Login piden URL de «Deauthorize callback» y «Data deletion request» | La doc leída no dice que sean obligatorios para pasar a Live, pero el panel los suele exigir. Usa la política de la web (abajo). |

## Despliegue (no se ha desplegado nada)

```powershell
cd apps/ig-autoreply
npx wrangler d1 create libretracks-ig-autoreply     # copia database_id a wrangler.toml
npx wrangler d1 migrations apply libretracks-ig-autoreply --remote
npx wrangler secret put IG_APP_SECRET
npx wrangler secret put IG_VERIFY_TOKEN             # invéntalo: cadena larga aleatoria
npx wrangler secret put IG_ACCESS_TOKEN             # el token de larga duración (guía, paso 6)
npx wrangler secret put STATS_SECRET
npx wrangler deploy
```

Pon también `IG_ACCOUNT_ID` en `[vars]` de `wrangler.toml`. Prueba: `curl -H "X-Stats-Secret: ..." https://<worker>.workers.dev/stats`.

## Guía de configuración en Meta: flujo Unified (el que ofrecen las apps nuevas)

Las apps nuevas ya no ven «API setup with Instagram login»: solo **API setup with Unified login**. Diferencias: host `graph.facebook.com`, token de usuario del sistema (SUAT), permisos `instagram_basic`, `instagram_manage_comments` e `instagram_manage_messages`, y el cron de renovación no se usa (`wrangler.toml` ya trae `GRAPH_HOST = "https://graph.facebook.com"`). El token caduca según lo que elijas al crear la configuración: elige **nunca** si te deja.

1. En Casos de uso > API de Instagram > *API setup with Unified login* > **Crear nueva configuración**: variación General, token de usuario del sistema, activos: tu cuenta de Instagram; permisos los tres de arriba (puedes quitar `ads_*` y `instagram_content_publish`).
2. Selecciona tu cuenta @libretracks y tu portfolio empresarial; la doc no aclara si exige una Página de Facebook vinculada: si te la pide, vincula una desde Business Suite.
3. Copia el token (SUAT) a `IG_ACCESS_TOKEN`, el App Secret a `IG_APP_SECRET` y el ID de la cuenta de Instagram a `IG_ACCOUNT_ID`.
4. «Configure webhooks» en esa misma pestaña: callback `https://<tu-worker>/webhook`, tu verify token, campo **comments**.
5. Suscribe la cuenta (host y token distintos que en el flujo clásico):
   ```powershell
   curl -X POST "https://graph.facebook.com/v27.0/<IG_ACCOUNT_ID>/subscribed_apps" -d "subscribed_fields=comments" -d "access_token=<SUAT>"
   ```
6. Privacy URL, modo Live y prueba, igual que abajo.

La alternativa clásica (Instagram Login) queda documentada a continuación y solo vale si tu app aún la ofrece.

## Guía clásica (Instagram Login)

1. **Cuenta de Instagram profesional y pública** (Creador o Empresa): Ajustes > Tipo de cuenta. Los reels deben ser públicos.
2. En <https://developers.facebook.com> crea una **app** de tipo «Empresa» (Business). Si pide cuenta de desarrollador, verifícala.
3. Añade el producto **Instagram** y entra en «API setup with Instagram login».
4. **Añade tu cuenta**: «Add account» e inicia sesión con tu cuenta profesional. Copia su **Instagram account ID** a `IG_ACCOUNT_ID`.
5. **Permisos**: asegúrate de que la app tiene `instagram_business_basic`, `instagram_business_manage_comments` y `instagram_business_manage_messages`.
6. **Token**: en el mismo panel, «Generate token» junto a tu cuenta, aceptando los tres permisos. Comprueba que es de larga duración (ver más abajo); ese es `IG_ACCESS_TOKEN`. Copia también el **App secret** (Ajustes de la app > Básico) a `IG_APP_SECRET`.
7. **Webhook**: despliega el Worker y, en «Configure webhooks», callback URL `https://<tu-worker>/webhook` y el verify token que pusiste en `IG_VERIFY_TOKEN`. Pulsa «Verify and save». Suscríbete a los campos **comments** y **messaging_postbacks** (este último hace falta para el botón). Después suscribe la cuenta:
   ```powershell
   curl -X POST "https://graph.instagram.com/v27.0/<IG_ACCOUNT_ID>/subscribed_apps?subscribed_fields=comments&access_token=<TOKEN>"
   ```
   Debe responder `{"success":true}`.
8. **Política de privacidad**: Ajustes de la app > Básico: «Privacy Policy URL» = `https://libretracks.com/es/privacy`. En «Data deletion» pon la misma URL: la sección «Respuestas automáticas de Instagram» explica cómo pedir el borrado por correo (si el panel exige un callback automático, usa «instrucciones» en lugar de «callback»).
9. **Live**: interruptor «App Mode» arriba del panel, de Development a **Live**. Sin esto no llegan webhooks reales.
10. **Prueba**: comenta «LINK» desde OTRA cuenta en un reel (la tuya se ignora a propósito) y mira `/stats` y `npx wrangler tail`. Si no llegan eventos con la app en Live, probablemente se pide Advanced Access: entonces Permisos y características > solicita Advanced Access (App Review con un screencast del flujo y Business Verification).

**Token de larga duración**: el de «Generate token» no está documentado como larga duración. Si `expires_in` es de ~1 hora, cámbialo:
`GET https://graph.instagram.com/access_token?grant_type=ig_exchange_token&client_secret=<APP_SECRET>&access_token=<CORTO>`.
El cron lo renueva cada semana (solo se puede renovar con más de 24 h y antes de caducar; si pasan 60 días sin renovarse hay que generar otro). `/stats` muestra `token_refreshed_at` y `token_refresh_error`.

## Notas

- Si el DM falla (p. ej. pasaron los 7 días), queda en `sends` con `ok = 0` y el error; Meta no reintenta porque ya respondimos 200.
- Para volver a procesar un comentario, borra su fila de `processed_comments`.
