/**
 * Human size for the confirmation: MB under a gigabyte (a handful of stems),
 * GB with one decimal above (a set with video).
 */
export function formatCollectSize(bytes: number): string {
  const gigabyte = 1024 ** 3;
  if (bytes >= gigabyte) {
    return `${(bytes / gigabyte).toFixed(1)} GB`;
  }
  return `${Math.max(1, Math.round(bytes / 1024 ** 2))} MB`;
}

/** Whether the copies clearly do not fit, when the free space is known. */
export function collectDoesNotFit(totalBytes: number, freeBytes: number | null): boolean {
  return freeBytes !== null && totalBytes > freeBytes;
}
