import { cx } from "./ui";

export type TabKey = "collector" | "downloads";

interface TabsProps {
  active: TabKey;
  onChange: (tab: TabKey) => void;
  collectorCount: number;
  downloadsCount: number;
}

function TabButton({
  label,
  count,
  active,
  onClick,
}: {
  label: string;
  count: number;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cx(
        "flex items-center gap-2 rounded-full px-3.5 py-1.5 text-[12.5px] transition-colors",
        active
          ? "bg-white/[0.07] text-ink shadow-[inset_0_1px_0_rgba(255,255,255,0.05)]"
          : "text-muted hover:text-ink/80",
      )}
    >
      {label}
      <span
        className={cx(
          "tabular rounded-full px-1.5 py-[1px] text-[10.5px] leading-4",
          active ? "bg-white/[0.08] text-ink/80" : "bg-white/[0.04] text-muted",
        )}
      >
        {count}
      </span>
    </button>
  );
}

export function Tabs({ active, onChange, collectorCount, downloadsCount }: TabsProps) {
  return (
    <div className="flex items-center px-5 py-3.5">
      <div className="flex items-center gap-1 rounded-full border border-line bg-surface/70 p-1">
        <TabButton
          label="Collecteur"
          count={collectorCount}
          active={active === "collector"}
          onClick={() => onChange("collector")}
        />
        <TabButton
          label="Téléchargements"
          count={downloadsCount}
          active={active === "downloads"}
          onClick={() => onChange("downloads")}
        />
      </div>
    </div>
  );
}
