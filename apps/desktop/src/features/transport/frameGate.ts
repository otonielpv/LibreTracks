// Puerta de fotogramas para los bucles de rAF permanentes del transporte.
//
// El timeline, el cabezal, la barra de desplazamiento y los hotspots siguen a
// refs que el camino caliente muta SIN avisar (a propósito, ver
// docs/REDESIGN_transport_refs_to_stores.md). Por eso cada uno corre un bucle
// de rAF que compara y sólo escribe si algo cambió. Con el transporte parado
// y nadie tocando nada, esos ~10 bucles siguen despertando al WebView en cada
// vsync: en un Oppo A5 con una sesión abierta y parada, la cadena de pintado
// se comía ~un núcleo entero (docs/internal/PLAY_CLOSED_TESTING_LOG.md, 22),
// y en una pantalla de 120 Hz el doble.
//
// La puerta deja correr los bucles mientras haya actividad y los aparca
// cuando lleva IDLE_AFTER_MS sin haberla. Abren la puerta:
//   - reproducir (nunca se aparca con el transporte en marcha);
//   - cualquier entrada del usuario (puntero, rueda, teclado, scroll, resize);
//   - que un bucle haya escrito algo en este fotograma (markFrameActivity):
//     mientras algo se mueve —una animación, una caída, teselas que llegan—
//     la puerta sigue abierta.
// Y dan un solo fotograma a los aparcados (nudgeFrameGate), por si traen
// algo que pintar:
//   - cualquier cambio del store de transporte;
//   - un render de React de quien usa la puerta (useFrameGateWake), porque
//     las props llegan a los bucles por refs espejo.
// Esas dos no abren la puerta porque llegan solas en reposo: los sondeos de
// transporte, recursos y ondas re-renderizan el panel cada ~1 s y la
// tenían abierta casi siempre. Si ese fotograma pinta algo, el bucle llama a
// markFrameActivity y la puerta se abre; si no, se vuelven a aparcar.
// Así sólo se aparca cuando NINGÚN bucle ha tenido nada que hacer durante
// medio segundo.

import { useLayoutEffect } from "react";
import { useTransportStore } from "./store";

const IDLE_AFTER_MS = 500;

const WAKE_EVENTS = [
  "pointerdown",
  "pointermove",
  "pointerup",
  "pointercancel",
  "touchstart",
  "touchmove",
  "touchend",
  "wheel",
  "keydown",
  "keyup",
  "resize",
  "scroll",
  "focus",
  "visibilitychange",
] as const;

let lastActivityMs = -Infinity;
let installed = false;
let parkedSeq = 0;
// Aparcados: id devuelto al llamante -> callback.
const parked = new Map<number, FrameRequestCallback>();
// Despertados: id del llamante -> id real de rAF, para que cancelar funcione
// aunque el llamante guarde el id que le dimos al aparcarlo.
const woken = new Map<number, number>();

// ── Un solo rAF real para todos ──────────────────────────────────────────────
// Cada bucle pedía su propio requestAnimationFrame: ~7 callbacks por frame, y
// en el WebView de Android la propia llamada a rAF costaba 30–50 ms/s
// (Tab A7, 2026-12-05). Aquí se encolan y corren todos en UN rAF, en el orden
// en que se pidieron, como harían los rAF nativos. Lo que se pida durante la
// pasada va al frame siguiente, también como en los nativos.
let sharedSeq = 0;
const sharedQueue = new Map<number, FrameRequestCallback>();
let sharedFrameId: number | null = null;
let sharedRequestedAt = 0;
// Si el rAF real se perdió (un test que tira su cola de rAF falsos, una
// pestaña que no pinta), se vuelve a pedir en vez de esperar para siempre.
const SHARED_FRAME_STALE_MS = 250;

function flushSharedFrame(time: number) {
  sharedFrameId = null;
  const batch = [...sharedQueue.values()];
  sharedQueue.clear();
  for (const callback of batch) {
    try {
      callback(time);
    } catch (error) {
      // Un callback que falla no se lleva por delante a los demás del frame.
      setTimeout(() => {
        throw error;
      });
    }
  }
}

/** Como `requestAnimationFrame`, pero compartiendo un rAF real con los demás.
 * Sin puerta: corre aunque la interfaz esté en reposo (los medidores caen
 * después de parar). */
export function requestSharedFrame(callback: FrameRequestCallback): number {
  sharedSeq += 1;
  sharedQueue.set(sharedSeq, callback);
  const now = performance.now();
  const stale = now - sharedRequestedAt > SHARED_FRAME_STALE_MS || now < sharedRequestedAt;
  if (sharedFrameId === null || stale) {
    if (sharedFrameId !== null) {
      window.cancelAnimationFrame(sharedFrameId);
    }
    sharedRequestedAt = now;
    sharedFrameId = window.requestAnimationFrame(flushSharedFrame);
  }
  return sharedSeq;
}

export function cancelSharedFrame(id: number) {
  sharedQueue.delete(id);
  if (sharedQueue.size === 0 && sharedFrameId !== null) {
    window.cancelAnimationFrame(sharedFrameId);
    sharedFrameId = null;
  }
}

function isPlaying() {
  return useTransportStore.getState().playback?.playbackState === "playing";
}

function install() {
  if (installed || typeof window === "undefined") return;
  installed = true;
  lastActivityMs = performance.now();
  const wake = () => markFrameActivity();
  for (const type of WAKE_EVENTS) {
    window.addEventListener(type, wake, { capture: true, passive: true });
  }
  useTransportStore.subscribe(() => nudgeFrameGate());
}

/** Algo ha cambiado: mantener (o volver a poner) los bucles en marcha. */
export function markFrameActivity() {
  lastActivityMs = performance.now();
  releaseParked();
}

/** Da un fotograma a los bucles aparcados sin abrir la puerta. */
export function nudgeFrameGate() {
  releaseParked();
}

function releaseParked() {
  if (parked.size === 0) return;
  const waking = [...parked];
  parked.clear();
  for (const [id, callback] of waking) {
    const sharedId = requestSharedFrame((time) => {
      woken.delete(id);
      callback(time);
    });
    woken.set(id, sharedId);
  }
}

/** Como `requestAnimationFrame`, pero aparca el callback si no hay actividad. */
export function requestGatedFrame(callback: FrameRequestCallback): number {
  install();
  const idle =
    performance.now() - lastActivityMs > IDLE_AFTER_MS && !isPlaying();
  if (!idle) {
    return requestSharedFrame(callback);
  }
  parkedSeq -= 1;
  parked.set(parkedSeq, callback);
  return parkedSeq;
}

export function cancelGatedFrame(id: number) {
  if (id >= 0) {
    cancelSharedFrame(id);
    return;
  }
  parked.delete(id);
  const sharedId = woken.get(id);
  if (sharedId !== undefined) {
    cancelSharedFrame(sharedId);
    woken.delete(id);
  }
}

/** Un fotograma en cada render: las props llegan a los bucles por refs. */
export function useFrameGateWake() {
  useLayoutEffect(() => {
    nudgeFrameGate();
  });
}

/** Sólo para tests. */
export function resetFrameGateForTests() {
  lastActivityMs = performance.now();
  parked.clear();
  woken.clear();
  sharedQueue.clear();
  sharedFrameId = null;
}
