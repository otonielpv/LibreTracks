import { memo, useEffect, useRef } from "react";

import {
  DEFAULT_METER_FALLOFF_DB_PER_SECOND,
  METER_ACTIVE_EPSILON_DB,
  METER_CLIP_HOLD_MS,
  METER_CLIP_THRESHOLD,
  METER_MIN_DB,
  METER_PEAK_DECAY_DB_PER_SECOND,
  METER_PEAK_HOLD_MS,
  type MeterOrientation,
  meterStyleFromDb,
  peakHoldStyleFromDb,
  peakToMeterDb,
  stepMeterDb,
} from "@libretracks/shared/meterBallistics";

import { useSongStore } from "../songStore";
import { useMeterStore, type TrackMeterState } from "../meterStore";
import { registerMeter, selectMeter } from "./meterTicker";
import { observeMeterVisibility } from "./meterVisibility";

const EMPTY_METER: TrackMeterState = {
  leftPeak: 0,
  rightPeak: 0,
};

const CHANNEL_COUNT = 2;

type ChannelAnimationState = {
  currentDb: number;
  targetDb: number;
  clipHoldUntil: number;
  peakHoldDb: number;
  peakHoldUntil: number;
};

type ChannelElements = {
  bar: HTMLDivElement | null;
  peak: HTMLDivElement | null;
  clip: HTMLDivElement | null;
  /** Último valor escrito por propiedad: un medidor quieto no vuelve a
   * escribir estilos (cada escritura invalida estilo y pintado). */
  written: Record<string, string>;
};

function writeStyle(
  elements: ChannelElements,
  element: HTMLDivElement | null,
  key: string,
  property: "clipPath" | "opacity" | "transform",
  value: string,
) {
  if (!element || elements.written[key] === value) {
    return;
  }
  elements.written[key] = value;
  element.style[property] = value;
}

/** Raw peaks per channel, left then right. Each side gets its own bar; a mono
 * source panned centre arrives as two equal peaks. Until stereo meters, the
 * header showed `Math.max` of both and hid where the signal sat.
 *
 * A track converted to mono shows ONE bar, like Ableton: its channels carry
 * the same signal, so the bar takes the louder side. */
export function channelPeaks(meter: TrackMeterState, mono = false): [number, number] {
  if (mono) {
    const peak = Math.max(meter.leftPeak, meter.rightPeak);
    return [peak, peak];
  }
  return [meter.leftPeak, meter.rightPeak];
}

function idleChannel(): ChannelAnimationState {
  return {
    currentDb: peakToMeterDb(0),
    targetDb: peakToMeterDb(0),
    clipHoldUntil: 0,
    peakHoldDb: METER_MIN_DB,
    peakHoldUntil: 0,
  };
}

function applyChannel(
  elements: ChannelElements,
  channel: ChannelAnimationState,
  now: number,
  orientation: MeterOrientation,
) {
  const bar = meterStyleFromDb(channel.currentDb, orientation);
  writeStyle(elements, elements.bar, "barClip", "clipPath", bar.clipPath);
  writeStyle(elements, elements.bar, "barOpacity", "opacity", bar.opacity);

  const isClipping = now <= channel.clipHoldUntil;
  writeStyle(elements, elements.clip, "clipOpacity", "opacity", isClipping ? "1" : "0");
  writeStyle(elements, elements.clip, "clipTransform", "transform", isClipping ? "scale(1)" : "scale(0)");

  const peak = peakHoldStyleFromDb(channel.peakHoldDb, orientation);
  const peakVisible = channel.peakHoldDb > METER_MIN_DB + METER_ACTIVE_EPSILON_DB;
  writeStyle(elements, elements.peak, "peakTransform", "transform", peak.transform);
  writeStyle(elements, elements.peak, "peakOpacity", "opacity", peakVisible ? peak.opacity : "0");
}

/** Advance one channel's ballistics; returns whether it is still moving. */
function stepChannel(channel: ChannelAnimationState, now: number, elapsedMs: number) {
  channel.currentDb = stepMeterDb(
    channel.currentDb,
    channel.targetDb,
    elapsedMs,
    DEFAULT_METER_FALLOFF_DB_PER_SECOND,
  );

  // Estrictamente mayor: con `>=`, un nivel quieto (o el silencio, -60 contra
  // -60) renovaba la retención en cada frame y el reloj no paraba nunca.
  if (channel.currentDb > channel.peakHoldDb) {
    channel.peakHoldDb = channel.currentDb;
    channel.peakHoldUntil = now + METER_PEAK_HOLD_MS;
  } else if (now > channel.peakHoldUntil) {
    channel.peakHoldDb = stepMeterDb(
      channel.peakHoldDb,
      channel.currentDb,
      elapsedMs,
      METER_PEAK_DECAY_DB_PER_SECOND,
    );
  }

  const moving =
    Math.abs(channel.currentDb - channel.targetDb) > METER_ACTIVE_EPSILON_DB ||
    channel.peakHoldDb > channel.currentDb + METER_ACTIVE_EPSILON_DB ||
    now <= channel.clipHoldUntil ||
    now <= channel.peakHoldUntil;

  if (!moving) {
    channel.currentDb = channel.targetDb;
    channel.peakHoldDb = channel.currentDb;
  }
  return moving;
}

/** Fija el objetivo; devuelve si hay algo que animar (objetivo distinto del
 * nivel actual, pico nuevo o clip). Dos lecturas que caen en el mismo dB del
 * medidor, como dos silencios, no despiertan al reloj. */
function setChannelTarget(channel: ChannelAnimationState, rawPeak: number, now: number) {
  channel.targetDb = peakToMeterDb(rawPeak);
  let changed = Math.abs(channel.targetDb - channel.currentDb) > METER_ACTIVE_EPSILON_DB;
  if (rawPeak >= METER_CLIP_THRESHOLD) {
    channel.clipHoldUntil = now + METER_CLIP_HOLD_MS;
    changed = true;
  }
  if (channel.targetDb > channel.peakHoldDb) {
    channel.peakHoldDb = channel.targetDb;
    channel.peakHoldUntil = now + METER_PEAK_HOLD_MS;
    changed = true;
  }
  return changed;
}

type SongState = ReturnType<typeof useSongStore.getState>;
type SongTrack = NonNullable<SongState["song"]>["tracks"][number];

// Índice id → pista por canción. Cada edición publica una canción nueva, así
// que se reconstruye una vez por edición y no una vez por medidor: con
// `tracks.find` en el selector, N medidores hacían N búsquedas de N pistas.
const trackIndexBySong = new WeakMap<object, Map<string, SongTrack>>();

function trackById(song: SongState["song"], id: string): SongTrack | undefined {
  if (!song) {
    return undefined;
  }
  let index = trackIndexBySong.get(song);
  if (!index) {
    index = new Map(song.tracks.map((track) => [track.id, track]));
    trackIndexBySong.set(song, index);
  }
  return index.get(id);
}

type StereoMeterProps = {
  /** Una pista (`meters`) o el master de una canción (`regionMeters`). */
  source: "track" | "region";
  id: string;
  orientation: MeterOrientation;
  className: string;
};

function StereoMeterComponent({ source, id, orientation, className }: StereoMeterProps) {
  // «Convertir a mono» de la pista: un solo canal en el medidor. El master de
  // una canción no tiene esa opción.
  const mono = useSongStore(
    (state) => source === "track" && (trackById(state.song, id)?.channelMode ?? "stereo") !== "stereo",
  );
  const monoRef = useRef(mono);
  monoRef.current = mono;
  // Styles are written through refs, never setState: this animates at 60 fps
  // for every visible track while playing.
  const elementsRef = useRef<ChannelElements[]>(
    Array.from({ length: CHANNEL_COUNT }, () => ({ bar: null, peak: null, clip: null, written: {} })),
  );
  const animationRef = useRef<{
    lastFrameAt: number;
    channels: ChannelAnimationState[];
  }>({
    lastFrameAt: 0,
    channels: Array.from({ length: CHANNEL_COUNT }, idleChannel),
  });

  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const animation = animationRef.current;
    const elements = elementsRef.current;
    // Fuera de pantalla no se pinta ni se anima (ver meterVisibility.ts).
    let visible = true;

    const applyAll = (now: number) => {
      animation.channels.forEach((channel, index) => {
        applyChannel(elements[index], channel, now, orientation);
      });
    };

    // The shared ticker calls this once per frame while the meter moves.
    const step = (now: number) => {
      if (!visible) {
        animation.lastFrameAt = 0;
        return false;
      }
      const elapsedMs = animation.lastFrameAt > 0 ? now - animation.lastFrameAt : 16.67;
      animation.lastFrameAt = now;

      let moving = false;
      for (const channel of animation.channels) {
        if (stepChannel(channel, now, elapsedMs)) {
          moving = true;
        }
      }
      applyAll(now);

      if (!moving) {
        animation.lastFrameAt = 0;
      }
      return moving;
    };

    const registration = registerMeter({
      source,
      id,
      step,
      onMeter: (meter) => {
        const peaks = channelPeaks(meter ?? EMPTY_METER, monoRef.current);
        const now = performance.now();
        let changed = false;
        animation.channels.forEach((channel, index) => {
          if (setChannelTarget(channel, peaks[index], now)) {
            changed = true;
          }
        });
        if (changed && visible) {
          registration.wake();
        }
      },
    });

    // Coloca el medidor en el nivel actual del store, sin animar: al montar y
    // al volver a la vista tras estar fuera de pantalla.
    const seat = () => {
      const currentPeaks = channelPeaks(
        selectMeter(useMeterStore.getState(), source, id) ?? EMPTY_METER,
        monoRef.current,
      );
      animation.lastFrameAt = 0;
      animation.channels.forEach((channel, index) => {
        channel.currentDb = peakToMeterDb(currentPeaks[index]);
        channel.targetDb = channel.currentDb;
        channel.peakHoldDb = channel.currentDb;
        channel.peakHoldUntil = 0;
        channel.clipHoldUntil = 0;
      });
      applyAll(performance.now());
    };
    seat();

    const root = rootRef.current;
    const stopObserving = root
      ? observeMeterVisibility(root, (nextVisible) => {
          if (nextVisible === visible) return;
          visible = nextVisible;
          if (visible) seat();
        })
      : () => {};

    return () => {
      stopObserving();
      registration.unregister();
      animation.lastFrameAt = 0;
      animation.channels = Array.from({ length: CHANNEL_COUNT }, idleChannel);
      applyAll(0);
    };
    // Re-seat the bars when the track switches between mono and stereo.
  }, [source, id, mono, orientation]);

  const idleMeterStyle = meterStyleFromDb(peakToMeterDb(0), orientation);

  return (
    <div
      ref={rootRef}
      className={`${className}${mono ? " is-mono" : ""}${
        orientation === "horizontal" ? " is-horizontal" : ""
      }`}
      aria-hidden="true"
    >
      {elementsRef.current.slice(0, mono ? 1 : CHANNEL_COUNT).map((channelElements, index) => (
        <div className="lt-track-meter-channel" key={index}>
          <div
            className="lt-track-meter-bar"
            ref={(node) => {
              if (channelElements.bar !== node) channelElements.written = {};
              channelElements.bar = node;
            }}
            style={idleMeterStyle}
          />
          <div
            className="lt-track-meter-peak"
            ref={(node) => {
              if (channelElements.peak !== node) channelElements.written = {};
              channelElements.peak = node;
            }}
          />
          <div
            className="lt-track-meter-clip"
            ref={(node) => {
              if (channelElements.clip !== node) channelElements.written = {};
              channelElements.clip = node;
            }}
          />
        </div>
      ))}
    </div>
  );
}

const StereoMeter = memo(StereoMeterComponent);

type TrackMeterProps = {
  trackId: string;
};

function TrackMeterComponent({ trackId }: TrackMeterProps) {
  return (
    <StereoMeter source="track" id={trackId} orientation="vertical" className="lt-track-meter" />
  );
}

export const TrackMeter = memo(TrackMeterComponent);

type SongMasterMeterProps = {
  regionId: string;
  /** Para colgar los estilos de cada sitio (vista compacta, barra del timeline). */
  className?: string;
  /** Vertical en la tira del master de la consola de Setlist, como las pistas. */
  orientation?: "horizontal" | "vertical";
};

/** Medidor estéreo horizontal del master de una canción: L arriba, R abajo.
 * Va dentro de la ranura de su fader, debajo del cap. */
function SongMasterMeterComponent({
  regionId,
  className = "",
  orientation = "horizontal",
}: SongMasterMeterProps) {
  return (
    <StereoMeter
      source="region"
      id={regionId}
      orientation={orientation}
      // lt-song-master-meter is the horizontal in-slot look (full width, no
      // flex). On a vertical strip it squeezed the fader next to it to 0 px.
      className={`lt-track-meter${orientation === "horizontal" ? " lt-song-master-meter" : ""} ${className}`.trim()}
    />
  );
}

export const SongMasterMeter = memo(SongMasterMeterComponent);
