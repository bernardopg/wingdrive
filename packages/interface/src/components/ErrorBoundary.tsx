import { Component, type ErrorInfo, type ReactNode } from "react";
import { useTranslation } from "../i18n";

interface ErrorBoundaryProps {
	children: ReactNode;
}

interface ErrorBoundaryState {
	error: Error | null;
}

function ErrorFallback({
	error,
	onReset,
}: {
	error: Error;
	onReset: () => void;
}) {
	const { t } = useTranslation("common");
	return (
		// The window itself does not scroll, and the details can be longer than a small one.
		<div className="flex h-screen overflow-auto bg-app p-8">
			<div className="m-auto max-w-2xl rounded-lg border border-app-line bg-app-box p-8 shadow-lg">
				<h1 className="mb-4 text-2xl font-bold text-ink">
					{t("errorBoundary.title")}
				</h1>
				<p className="mb-4 text-ink-dull">
					{t("errorBoundary.message")}
				</p>
				<details className="mb-4">
					<summary className="cursor-pointer text-sm text-ink-faint hover:text-ink-dull">
						{t("errorBoundary.details")}
					</summary>
					<pre className="mt-2 overflow-auto rounded bg-app-dark-box p-4 text-xs text-ink-faint">
						{error.toString()}
						{error.stack}
					</pre>
				</details>
				<button
					onClick={onReset}
					className="rounded bg-accent px-4 py-2 text-accent-ink hover:bg-accent-deep"
				>
					{t("errorBoundary.reload")}
				</button>
			</div>
		</div>
	);
}

/**
 * Error boundary for catching and displaying React errors.
 *
 * Must be a class component as React doesn't provide hook-based error boundaries yet.
 * The fallback UI is extracted as a functional component for cleaner code.
 */
export class ErrorBoundary extends Component<
	ErrorBoundaryProps,
	ErrorBoundaryState
> {
	state: ErrorBoundaryState = { error: null };

	static getDerivedStateFromError(error: Error): ErrorBoundaryState {
		return { error };
	}

	componentDidCatch(error: Error, errorInfo: ErrorInfo) {
		console.error("ErrorBoundary caught an error:", error, errorInfo);
	}

	handleReset = () => {
		window.location.reload();
	};

	render() {
		if (this.state.error) {
			return (
				<ErrorFallback
					error={this.state.error}
					onReset={this.handleReset}
				/>
			);
		}

		return this.props.children;
	}
}
