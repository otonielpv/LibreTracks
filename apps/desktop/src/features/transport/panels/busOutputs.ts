/** Physical stereo pairs of the Master and Monitor buses (Settings › Audio). */

type Pair = readonly [number, number];

const toRoute = ([left, right]: Pair) => `ext:${left}-${right}`;

function parseRoute(route: string): Pair | null {
  const match = /^ext:(\d+)-(\d+)$/.exec(route);
  return match ? [Number(match[1]), Number(match[2])] : null;
}

/** Consecutive enabled channels, the same pairs the track routes offer. */
function stereoPairs(channels: readonly number[]): Pair[] {
  return channels.flatMap((channel) =>
    channels.includes(channel + 1) ? [[channel, channel + 1] as const] : [],
  );
}

export type BusOutputChoices = {
  /** Routes the select offers, besides "auto". */
  options: string[];
  /** Where "auto" plays now; null = no pair of its own (Monitor → Master). */
  automatic: string | null;
  /** The saved route cannot be used now, so the engine plays "auto". */
  unavailable: boolean;
};

/**
 * What each selector offers, and where "auto" lands. Mirrors the engine's
 * `slot_order_for_buses` (device_channel_layout.h): an output that is not
 * enabled counts as automatic, and so does a Monitor that shares a channel
 * with the Master.
 */
export function busOutputChoices(
  enabledChannels: readonly number[],
  masterOutput: string,
  monitorOutput: string,
): { master: BusOutputChoices; monitor: BusOutputChoices } {
  const channels = [...enabledChannels].sort((left, right) => left - right);
  const resolve = (route: string, free: readonly number[]) => {
    const pair = parseRoute(route);
    return pair && pair.every((channel) => free.includes(channel)) ? pair : null;
  };
  const choices = (route: string, free: readonly number[]): BusOutputChoices => ({
    options: stereoPairs(free).map(toRoute),
    automatic: free.length >= 2 ? toRoute([free[0], free[1]]) : null,
    unavailable: route !== "auto" && !resolve(route, free),
  });

  const masterChannels = resolve(masterOutput, channels) ?? channels.slice(0, 2);
  const free = channels.filter((channel) => !masterChannels.includes(channel));
  return { master: choices(masterOutput, channels), monitor: choices(monitorOutput, free) };
}
