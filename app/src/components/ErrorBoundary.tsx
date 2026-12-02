import { Component, type ReactNode } from "react";

// Without this, any render error unmounts everything and leaves a blank window.
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="center">
        <div className="card">
          <h1>The window hit an error</h1>
          <p className="error mono small">{this.state.error.message}</p>
          <p className="muted small">
            The connection keeps running in the background; reloading brings you back.
          </p>
          <button onClick={() => location.reload()}>Reload</button>
        </div>
      </div>
    );
  }
}
