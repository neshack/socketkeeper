import { useId, type ReactNode } from "react";
import { Icon } from "./Icon";

interface CollapsiblePanelProps {
  title: string;
  meta?: string;
  open: boolean;
  onToggle: () => void;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}

export function CollapsiblePanel({
  title,
  meta,
  open,
  onToggle,
  actions,
  children,
  className,
}: CollapsiblePanelProps) {
  const contentId = useId();

  return (
    <section className={className ? `collapsible ${className}` : "collapsible"} data-open={open}>
      <div className="collapsible-bar">
        <button
          type="button"
          className="collapsible-trigger"
          aria-expanded={open}
          aria-controls={contentId}
          onClick={onToggle}
        >
          <span className="collapsible-chevron">
            <Icon name="chevronRight" size={14} />
          </span>
          <span>{title}</span>
          {meta && <span className="collapsible-meta">{meta}</span>}
        </button>
        {actions && <div className="collapsible-actions">{actions}</div>}
      </div>

      <div id={contentId} className="collapsible-grid" aria-hidden={!open}>
        <div className="collapsible-inner">{children}</div>
      </div>
    </section>
  );
}
