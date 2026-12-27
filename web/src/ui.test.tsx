import { render, screen } from "@testing-library/react";
import { confirmedShare, problems, type Adoption } from "./api";
import { AdoptionBar, StateBadge, relative } from "./ui";

const a = (over: Partial<Adoption> = {}): Adoption => ({
  head_seq: 3,
  consumers: 10,
  stale: 1,
  states: { confirmed: 5, applied: 1, delivered: 1, pending: 0, rejected: 1, failed: 1 },
  ...over,
});

describe("AdoptionBar", () => {
  it("describes every non-empty state in its accessible name", () => {
    render(<AdoptionBar a={a()} />);
    const bar = screen.getByRole("img");
    expect(bar).toHaveAccessibleName("Version 3: 5 confirmed, 1 applied, 1 delivered, 1 rejected, 1 failed, 1 stale of 10");
    expect(screen.getByText("5 confirmed")).toBeInTheDocument();
    expect(screen.queryByText(/pending/)).not.toBeInTheDocument();
  });

  it("says when nothing is published or nobody consumes it", () => {
    const { rerender } = render(<AdoptionBar a={a({ head_seq: null })} />);
    expect(screen.getByText("Nothing published")).toBeInTheDocument();
    rerender(<AdoptionBar a={a({ consumers: 0 })} />);
    expect(screen.getByText("#3 · no consumers yet")).toBeInTheDocument();
  });
});

describe("StateBadge", () => {
  it("shows stale over the adoption state", () => {
    render(<StateBadge state="confirmed" stale />);
    expect(screen.getByText("Stale")).toBeInTheDocument();
  });
});

describe("helpers", () => {
  it("counts problems and confirmed share", () => {
    expect(problems(a())).toBe(3);
    expect(confirmedShare(a())).toBe(0.5);
    expect(confirmedShare(a({ consumers: 0 }))).toBe(0);
  });

  it("formats relative times", () => {
    expect(relative(2)).toBe("just now");
    expect(relative(42)).toBe("42s ago");
    expect(relative(125)).toBe("2m ago");
    expect(relative(7300)).toBe("2h ago");
    expect(relative(200000)).toBe("2d ago");
  });
});
