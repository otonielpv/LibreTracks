// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import "./i18n";
import { DismissibleError } from "./DismissibleError";

afterEach(cleanup);

it("shows the error and lets the user close it", () => {
  const onDismiss = vi.fn();
  const { rerender } = render(<DismissibleError message="Bad file" onDismiss={onDismiss} />);
  expect(screen.getByRole("alert").textContent).toContain("Bad file");
  fireEvent.click(screen.getByRole("button"));
  expect(onDismiss).toHaveBeenCalledOnce();
  rerender(<DismissibleError message={null} onDismiss={onDismiss} />);
  expect(screen.queryByRole("alert")).toBeNull();
});
