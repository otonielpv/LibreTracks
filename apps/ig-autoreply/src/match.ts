/** Minúsculas y sin tildes: «LÍNK» y «link» comparan igual. */
export function normalize(text: string): string {
  return text.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();
}

/** Basta con que el comentario contenga «link» (p. ej. «LINK porfa», «link!!», «quiero el link»). */
export function mentionsLink(text: string): boolean {
  return normalize(text).includes("link");
}

/** Palabras clave de una regla: «link, enlace» -> ["link", "enlace"]; vacío = ["link"]. */
export function parseKeywords(keywords: string | null | undefined): string[] {
  const list = (keywords ?? "").split(",").map((k) => normalize(k).trim()).filter(Boolean);
  return list.length ? list : ["link"];
}

export function matchesKeywords(text: string, keywords: string | null | undefined): boolean {
  const t = normalize(text);
  return parseKeywords(keywords).some((k) => t.includes(k));
}
