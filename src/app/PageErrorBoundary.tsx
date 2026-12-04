import {
  Component,
  type ErrorInfo,
  type ReactNode,
} from "react";
import { ErrorPanel } from "../components/ui/ErrorSurface";

type PageErrorBoundaryProps = {
  page: string;
  title: string;
  description: string;
  retryLabel: string;
  detailsLabel?: string;
  copyLabel?: string;
  copiedLabel?: string;
  children?: ReactNode;
};

type PageErrorBoundaryState = {
  message: string | null;
};

export class PageErrorBoundary extends Component<
  PageErrorBoundaryProps,
  PageErrorBoundaryState
> {
  state: PageErrorBoundaryState = { message: null };

  static getDerivedStateFromError(error: unknown): PageErrorBoundaryState {
    return {
      message: error instanceof Error ? error.message : String(error),
    };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    console.error(
      `[Voxelight] page "${this.props.page}" failed to render`,
      error,
      info.componentStack,
    );
  }

  private retry = () => {
    this.setState({ message: null });
  };

  render() {
    if (this.state.message !== null) {
      return (
        <ErrorPanel
          className="vx-page-error"
          data-page-error={this.props.page}
          title={this.props.title}
          description={this.props.description}
          details={this.state.message}
          detailsLabel={this.props.detailsLabel}
          retryLabel={this.props.retryLabel}
          onRetry={this.retry}
          copyLabel={this.props.copyLabel}
          copiedLabel={this.props.copiedLabel}
        />
      );
    }

    return this.props.children;
  }
}
