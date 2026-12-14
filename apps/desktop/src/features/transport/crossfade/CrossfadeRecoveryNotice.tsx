import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";

import { isTauriApp } from "@libretracks/shared/desktopApi";

import "./crossfadeRecovery.css";

export const CROSSFADE_RECOVERY_EVENT = "session:crossfade-recovery";

export interface CrossfadeJunction {
  incomingRegionId: string;
  incomingName: string;
  outgoingName: string;
  seconds: number;
}

export interface CrossfadeRecovery {
  recovered: CrossfadeJunction[];
  dropped: CrossfadeJunction[];
}

/** El texto del aviso, o `null` si no hay nada que contar. */
export function crossfadeRecoveryMessages(
  recovery: CrossfadeRecovery,
  t: (key: string, options?: Record<string, unknown>) => string,
): string[] {
  const messages: string[] = [];
  if (recovery.recovered.length > 0) {
    messages.push(t("transport.status.crossfadeRecovered", { count: recovery.recovered.length }));
  }
  if (recovery.dropped.length > 0) {
    messages.push(
      t("transport.status.crossfadeDropped", {
        count: recovery.dropped.length,
        joins: recovery.dropped.map((j) => `${j.outgoingName} → ${j.incomingName}`).join(", "),
      }),
    );
  }
  return messages;
}

/**
 * Aviso al abrir una sesión que una versión vieja guardó encima (D13): cuántos
 * crossfades se recuperaron del libro y cuáles no. Se cierra con «Entendido».
 */
export function CrossfadeRecoveryNotice() {
  const { t } = useTranslation();
  const [recovery, setRecovery] = useState<CrossfadeRecovery | null>(null);

  useEffect(() => {
    if (!isTauriApp) return () => {};
    let disposed = false;
    let dispose: (() => void) | null = null;
    void listen<CrossfadeRecovery>(CROSSFADE_RECOVERY_EVENT, (event) => setRecovery(event.payload))
      .then((unlisten) => {
        if (disposed) unlisten();
        else dispose = unlisten;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      dispose?.();
    };
  }, []);

  if (!recovery) return null;
  const messages = crossfadeRecoveryMessages(recovery, t as never);
  if (messages.length === 0) return null;
  return (
    <div className="lt-crossfade-recovery" role="status">
      <div>
        {messages.map((message) => (
          <p key={message}>{message}</p>
        ))}
      </div>
      <button type="button" onClick={() => setRecovery(null)}>
        {t("transport.status.crossfadeRecoveryDismiss")}
      </button>
    </div>
  );
}
