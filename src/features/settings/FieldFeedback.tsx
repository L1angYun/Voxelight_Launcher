import { createContext, useContext } from "react";

/** The page's one active validation result, anchored to the field that owns it. */
export interface SettingsFieldFeedback {
  /** Stable id referenced by the input's aria-describedby. */
  id: string;
  /** The data-settings-target of the field wrapper that owns the input. */
  target: string;
  message: string;
}

export const SETTINGS_FIELD_ERROR_ID = "vx-settings-field-error";

export const SettingsFieldFeedbackContext = createContext<SettingsFieldFeedback | null>(null);

/**
 * Renders the page's validation line under the field it belongs to. The page
 * keeps one error at a time; other fields render nothing.
 */
export function SettingsFieldError({ target }: { target: string }) {
  const feedback = useContext(SettingsFieldFeedbackContext);
  if (!feedback || feedback.target !== target) return null;
  return (
    <span id={feedback.id} className="vx-field__error">
      {feedback.message}
    </span>
  );
}
