export const DM_TEXT = `¡Hola! 👋 Gracias por tu interés en LibreTracks 🙌
Aquí lo tienes, es 100 % gratis:
👉 https://libretracks.com/es/download
Funciona en Windows, Mac, Linux, Android e iPhone. Incluye clic y voz guía, saltos de marca, cambio de tono, análisis de canciones, control desde el móvil y letra sincronizada con ProPresenter, FreeShow, Holyrics y OpenLP.
Si tienes cualquier duda al instalarlo, respóndeme por aquí y te ayudo 😊`;

export const INTRO_TEXT = `¡Hola! 👋 Gracias por tu interés en LibreTracks 🙌

Es 100 % gratis y funciona en Windows, Mac, Linux, Android e iPhone.

Pulsa el botón y te mando el enlace de descarga 👇`;

export const LINK_TEXT = `¡Aquí lo tienes! 🎶

Incluye clic y voz guía, saltos de marca, cambio de tono, análisis de canciones, control desde el móvil y letra sincronizada con ProPresenter, FreeShow, Holyrics y OpenLP.

Si tienes cualquier duda al instalarlo, respóndeme por aquí y te ayudo 😊`;

export const PUBLIC_REPLIES = [
  "¡Te lo acabo de enviar por privado! 📩",
  "¡Listo! Revisa tus mensajes 🙌",
  "¡Enviado! Si no lo ves, mira en Solicitudes 📩",
  "¡Ya lo tienes en privado! Cualquier duda me dices 🎶",
] as const;

/** Respuesta pública cuando Instagram no deja enviar el privado (cuenta que no admite solicitudes de mensaje). */
export const DM_BLOCKED_REPLY =
  "¡Hola! Instagram no me deja enviarte el mensaje privado 😔 Pero puedes conseguir LibreTracks gratis en 👉 https://libretracks.com/es 🎶 Disponible para Windows, Linux, Mac, Android e iOS.";

/** Valores integrados: lo que se envía si ninguna regla dice otra cosa. */
export const DEFAULTS = {
  mode: "button" as "button" | "direct",
  dm_text: DM_TEXT,
  intro_text: INTRO_TEXT,
  button_text: "Obtener el enlace",
  link_text: LINK_TEXT,
  link_button_text: "Descarga LibreTracks",
  link_url: "https://libretracks.com/es/download",
  public_replies: [...PUBLIC_REPLIES],
};
