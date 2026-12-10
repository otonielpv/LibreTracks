import type { TimelineDrop } from "./cueDropTarget";

/**
 * Lo que se pinta sobre el timeline mientras se arrastra un cue: el carril de
 * destino resaltado y una línea en el instante de caída. Son dos nodos del DOM
 * que se recolocan a mano (sin React ni setState) una vez por cuadro.
 */
let line: HTMLDivElement | null = null;
let lane: HTMLElement | null = null;

/** Quita toda línea de caída del documento, aunque la variable del módulo ya no
 * la conozca (recarga en caliente, dos instancias del panel...). */
function removeStrayLines() {
  document.querySelectorAll(".lt-cue-drop-line").forEach((node) => node.remove());
}

function ensureLine() {
  if (!line || !line.isConnected) {
    removeStrayLines();
    line = document.createElement("div");
    line.className = "lt-cue-drop-line";
    line.setAttribute("aria-hidden", "true");
    document.body.appendChild(line);
  }
  return line;
}

export function clearCueDropMarker() {
  removeStrayLines();
  line = null;
  lane?.classList.remove("is-cue-drop-target", "is-cue-drop-invalid");
  lane = null;
}

export function showCueDropMarker(
  drop: TimelineDrop,
  clientX: number,
  clientY: number,
  isMidiItem: boolean,
  isMidiTrack: (trackId: string) => boolean,
) {
  if (!drop.isOverTimeline) {
    clearCueDropMarker();
    return;
  }
  const row = (document.elementFromPoint(clientX, clientY) as HTMLElement | null)?.closest<HTMLElement>(
    ".lt-track-lane-row",
  );
  if (row !== lane) {
    lane?.classList.remove("is-cue-drop-target", "is-cue-drop-invalid");
    lane = row ?? null;
  }
  if (lane) {
    // Un clip MIDI fuera de un carril MIDI va a «Auto» (D6): se marca distinto.
    const direct = !isMidiItem || (drop.targetTrackId != null && isMidiTrack(drop.targetTrackId));
    lane.classList.toggle("is-cue-drop-target", direct);
    lane.classList.toggle("is-cue-drop-invalid", !direct);
  }
  const rect = (lane ?? document.body).getBoundingClientRect();
  const marker = ensureLine();
  const x = drop.previewClientX ?? clientX;
  marker.style.transform = `translate(${x}px, ${lane ? rect.top : 0}px)`;
  marker.style.height = lane ? `${rect.height}px` : "100vh";
}
