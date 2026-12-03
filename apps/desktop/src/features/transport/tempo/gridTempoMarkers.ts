import type { TempoMarkerSummary } from "@libretracks/shared/models";

/**
 * Las marcas de BPM que salen en la regla: solo las del clic y la rejilla.
 * Un punto de velocidad (`sourceBpm`) es del carril de tempo: cambia la
 * velocidad del audio y se edita allí, así que la regla no lo enseña aunque
 * la rejilla y el clic lo sigan (el audio va más rápido, los compases también).
 */
export function gridTempoMarkers<T extends Pick<TempoMarkerSummary, "sourceBpm">>(markers: readonly T[]): T[] {
  return markers.filter((marker) => marker.sourceBpm == null);
}
