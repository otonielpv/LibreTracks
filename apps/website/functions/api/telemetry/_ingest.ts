/// <reference types="@cloudflare/workers-types" />

/** What the two ingestion endpoints (events, operations) have in common. */

export const CORS_HEADERS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "POST, OPTIONS",
  "Access-Control-Allow-Headers": "Content-Type",
  "Access-Control-Max-Age": "86400",
};

const ALLOWED_OS = new Set([
  "windows",
  "macos",
  "linux",
  "android",
  "ios",
  "unknown",
]);
const ALLOWED_ARCH = new Set(["x86_64", "arm64", "unknown"]);
const ALLOWED_DEVICE_CLASS = new Set([
  "desktop",
  "mobile",
  "tablet",
  "unknown",
]);

export type DeviceFields = {
  version: string;
  dailyDeviceToken: string;
  os: string;
  arch: string;
  deviceClass: string;
};

export function response(status: number, body: Record<string, unknown>): Response {
  return Response.json(body, { status, headers: CORS_HEADERS });
}

export function isValidDevice(value: Record<string, unknown>): boolean {
  return (
    typeof value.version === "string" &&
    /^[0-9A-Za-z.+_-]{1,32}$/.test(value.version) &&
    typeof value.dailyDeviceToken === "string" &&
    /^[a-f0-9]{64}$/.test(value.dailyDeviceToken) &&
    typeof value.os === "string" &&
    ALLOWED_OS.has(value.os) &&
    typeof value.arch === "string" &&
    ALLOWED_ARCH.has(value.arch) &&
    typeof value.deviceClass === "string" &&
    ALLOWED_DEVICE_CLASS.has(value.deviceClass)
  );
}

/** Two letters from the edge, never the address; "XX" when unknown. */
export function edgeCountry(request: Request): string {
  const country = (request.cf as { country?: unknown } | undefined)?.country;
  return typeof country === "string" && /^[A-Z]{2}$/.test(country) ? country : "XX";
}
