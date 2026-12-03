import { Component, ReactNode } from "react";

/**
 * Keeps one panel's render error inside the panel: the rest of the page stays
 * up and the panel tries again when its data changes (`resetKey`).
 */
export class PanelBoundary extends Component<{ children: ReactNode; resetKey?: unknown; label?: string }, { failed: boolean; key: unknown }> {
  state = { failed: false, key: this.props.resetKey };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: { resetKey?: unknown }, state: { failed: boolean; key: unknown }) {
    return props.resetKey !== state.key ? { failed: false, key: props.resetKey } : null;
  }

  componentDidCatch(error: unknown) {
    console.warn("panel failed to render", error);
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="card p-5 text-[15px] text-soft" role="status">
        {this.props.label ?? "This part of the page"} couldn't show just now. It tries again with the next update.
      </div>
    );
  }
}
