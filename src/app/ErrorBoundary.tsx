import { Component, type ErrorInfo, type ReactNode } from "react";

/** Last-resort boundary: a render crash shows a recoverable message instead of a blank window. */
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  override state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("TUNR UI crashed", error, info.componentStack);
  }

  override render() {
    if (!this.state.error) return this.props.children;
    return (
      <div role="alert" className="grid h-full place-items-center bg-bg p-8">
        <div className="glass glass-dialog max-w-[480px] rounded-2xl p-6">
          <h1 className="text-lg font-semibold">Something went wrong</h1>
          <p className="mt-1 text-sm text-ink-3">The interface hit an unexpected error. Your data is safe.</p>
          <pre className="mt-4 max-h-40 overflow-auto rounded-md bg-bg p-3 text-xs text-ink-3">{this.state.error.message}</pre>
          <button
            type="button"
            onClick={() => window.location.reload()}
            className="pressable focus-ring mt-4 h-control rounded-md bg-gold px-4 text-sm font-semibold text-bg hover:bg-gold-2"
          >
            Reload interface
          </button>
        </div>
      </div>
    );
  }
}
