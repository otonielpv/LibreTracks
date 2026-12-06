/**
 * Tag the desktop backend returns when the user picks a `.ltset` but closes
 * the second dialog ("save imported session as"). Kept in step with
 * `IMPORT_DESTINATION_CANCELLED_TAG` in `src-tauri/src/commands/project.rs`.
 *
 * Closing that dialog used to be a silent no-op, so a user who did not expect
 * a save dialog after choosing the file saw "the import does nothing".
 */
export const IMPORT_DESTINATION_CANCELLED_TAG = "LT_IMPORT_DESTINATION_CANCELLED";

export function isImportDestinationCancelled(error: unknown): boolean {
  const message =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : "";
  return message.includes(IMPORT_DESTINATION_CANCELLED_TAG);
}
