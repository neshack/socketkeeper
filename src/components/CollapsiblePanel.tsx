import { useId, type ReactNode } from "react";
import { Icon } from "./Icon";

interface CollapsiblePanelProps {
  title: string;
  meta?: string;
  metaTone?: "default" | "live";
  icon?: ReactNode;
  tone?: "default" | "danger";
  open: boolean;
  onToggle: () => void;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}

export function CollapsiblePanel({
  title,
  meta,
  metaTone = "default",
  icon,
  tone = "default",
  open,
  onToggle,
  actions,
  children,
  className,
}: CollapsiblePanelProps) {
  const contentId = useId();

  return (
    <section
      className={className ? `collapsible ${className}` : "collapsible"}
      data-open={open}
      data-tone={tone}
    >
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
          {icon && <span className="collapsible-icon">{icon}</span>}
          <span className="collapsible-title">{title}</span>
          {meta && (
            <span className="collapsible-meta" data-tone={metaTone}>
              {meta}
            </span>
          )}
        </button>
        {actions && <div className="collapsible-actions">{actions}</div>}
      </div>

      <div id={contentId} className="collapsible-grid" aria-hidden={!open} inert={!open}>
        <div className="collapsible-inner">{children}</div>
      </div>
    </section>
  );
}
