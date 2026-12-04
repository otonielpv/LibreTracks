# Pendiente: huecos de i18n

Textos que no salen en el idioma elegido. La lista de 2026-09-14 (`Compas`,
botón `NUBE`, tarjetas de la vista compacta, `→ 1 acciones`, pestañas por
defecto del remote) quedó resuelta el 2026-12-04 junto con el resto de
literales en español que había en el código (carriles de la regla y del
timeline, ancho de columna de la compacta, selector de color, error al
preparar un audio en móvil, pestaña sin nombre del remote) y los
`aria-label` del máster de la barra de herramientas, que estaban en inglés fijo.

Desde entonces `apps/desktop/src/shared/i18n/localeFiles.test.ts` falla si un
`t("clave.literal")` no existe en `apps/desktop/src/locales/en.json`, que era
la causa de la mayoría: sin la clave en inglés se veía el `defaultValue`
español en cualquier idioma.

El 2026-12-04 también se tradujeron los textos sueltos del frontend que
quedaban (pantalla de error, mezclador y cabecera de la compacta, cambios de
nota, carriles, cabecera de pistas, avisos de color) y los títulos y filtros
de los diálogos de archivo de Rust, que estaban en español fijo: ahora salen
de `nativeDialogs.*` en los mismos JSON (`infra/ui_text.rs`).

## Lo que sigue sin traducir, a propósito o por ahora

- **Errores de Rust** (más de 100, en español o inglés): llegan a la interfaz
  como texto. `formatTransportError.ts` traduce los conocidos buscando trozos
  del mensaje; el resto sale tal cual. Lo bueno sería que Rust devolviera un
  código de error y el frontend lo tradujera.
- **Alias de colores por nombre de pista** y plantilla de banda
  (`TRACK_COLOR_GROUPS`, `state/song_templates.rs`): solo español e inglés,
  así que "Bateria" o "Baixo" no se colorean solos en portugués.
- **Notificación de Android** «Audio engine running»
  (`AudioPlaybackService.kt`) e instalador de Windows: solo inglés. Los textos
  de permisos de iOS están en inglés y español (`ios-localization/`).

- **PerfHud** (`features/transport/perf/PerfHud.tsx`): herramienta de
  desarrollo, textos sueltos en español e inglés.
- **Nombres automáticos** de canción y sesión ("Song 1"): salen de Rust
  (`state/song_edit.rs`) y solo hay inglés y español.
- **Voz guía**: las grabaciones existen en español e inglés; el selector las
  nombra "Español"/"English" fijo porque son idiomas de audio, no de la UI.
- **Notas de versión** y página de descarga: solo inglés y español
  (`shared/updateCheck.ts`).

## Cómo buscar más

Literales que no pasan por `t()` no los ve el test. Un barrido rápido:

```bash
grep -rnE '(aria-label|title|placeholder)="[^"{]*[A-Za-z]{3,}' --include=*.tsx apps/desktop/src apps/remote/src
```

Y para ver el estado real en pantalla, el arnés de capturas deja las siete
vistas en los dos idiomas de una pasada:

```bash
LT_README_SHOTS=1 LT_SHOTS_SESSION="/ruta/a/una/COPIA/song.ltsession" \
  npx wdio run tests/e2e/wdio.conf.ts --spec tests/e2e/specs/readme-shots.e2e.ts
```

Las imágenes publicadas del README y la web salen del binario compilado: al
cambiar textos que aparecen en ellas hay que volver a generarlas (receta en
`docs/RELEASE_PROCESS.md`, sección *Screenshots*).
