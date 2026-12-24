import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { Button, type ButtonProps } from "./Button";

const setup = (props: Partial<ButtonProps> = {}) => {
  const onClick = vi.fn<() => void>();
  render(<Button label="Save" onClick={onClick} {...props} />);
  return { onClick, button: screen.getByRole("button") as HTMLButtonElement };
};

describe("Button", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("shows its label", () => {
    const { button } = setup();
    expect(button).toHaveTextContent("Save");
    expect(button).toBeEnabled();
  });

  it("calls the handler", async () => {
    const { onClick, button } = setup();
    await userEvent.click(button);
    expect(onClick).toHaveBeenCalledOnce();
  });

  for (const size of ["small", "large"] as const) {
    it(`has the class for ${size}`, () => {
      const { button } = setup({ size });
      expect.soft(button.className).toContain(size);
    });
  }

  it("renders what is in it", () => {
    render(
      <Button label="a">
        <span>It&apos;s here</span>
      </Button>,
    );
    expect(screen.getByText("It's here")).toBeVisible();
  });
});
