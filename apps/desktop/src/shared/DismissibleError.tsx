import { useTranslation } from "react-i18next";

/** An error inside a panel, with a button to get rid of it. */
export function DismissibleError({
  message,
  onDismiss,
}: {
  message: string | null;
  onDismiss: () => void;
}) {
  const { t } = useTranslation();
  if (!message) return null;
  return (
    <div className="lt-dismissible-error" role="alert">
      <span>{message}</span>
      <button type="button" aria-label={t("common.dismiss")} onClick={onDismiss}>
        <span className="material-symbols-outlined" aria-hidden="true">
          close
        </span>
      </button>
    </div>
  );
}
