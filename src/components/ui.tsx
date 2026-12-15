import type { ButtonHTMLAttributes, ReactNode } from "react";

export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}

export function IconButton({
  label,
  children,
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  label: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cx(
        "grid h-7 w-7 shrink-0 place-items-center rounded-lg text-muted transition-colors",
        "hover:bg-white/[0.06] hover:text-ink disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-muted",
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

export function Switch({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className={cx(
        "relative h-[20px] w-[34px] shrink-0 rounded-full border transition-colors duration-200",
        checked
          ? "border-accent/50 bg-accent/90"
          : "border-line bg-white/[0.05] hover:bg-white/[0.08]",
      )}
    >
      <span
        className={cx(
          "absolute top-1/2 h-[15px] w-[15px] -translate-y-1/2 rounded-full shadow-[0_1px_2px_rgba(0,0,0,0.4)] transition-all duration-200",
          checked ? "left-[16px] bg-white" : "left-[2px] bg-white/60",
        )}
      />
    </button>
  );
}

const tones = {
  default: "border-line bg-white/[0.04] text-muted",
  accent: "border-accent/25 bg-accent/10 text-accent",
  ok: "border-ok/25 bg-ok/10 text-ok",
  danger: "border-danger/25 bg-danger/10 text-danger",
  warn: "border-warn/25 bg-warn/10 text-warn",
} as const;

export function Badge({
  children,
  tone = "default",
  className,
}: {
  children: ReactNode;
  tone?: keyof typeof tones;
  className?: string;
}) {
  return (
    <span
      className={cx(
        "inline-flex max-w-[140px] items-center truncate rounded-md border px-1.5 py-[1px] text-[10.5px] leading-4",
        tones[tone],
        className,
      )}
    >
      {children}
    </span>
  );
}

export function EmptyState({
  icon,
  title,
  hint,
}: {
  icon: ReactNode;
  title: string;
  hint: string;
}) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-2 px-8 py-16 text-center">
      <div className="mb-1 grid h-10 w-10 place-items-center rounded-xl border border-line bg-white/[0.02] text-muted">
        {icon}
      </div>
      <p className="text-[13px] font-medium text-ink/90">{title}</p>
      <p className="max-w-[320px] text-[11.5px] leading-relaxed text-muted">{hint}</p>
    </div>
  );
}
