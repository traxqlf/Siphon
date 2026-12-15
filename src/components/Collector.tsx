import { Check, FileText, Inbox, X } from "lucide-react";
import { basename } from "../lib/format";
import type { CollectorItem } from "../lib/types";
import { Badge, EmptyState, IconButton, cx } from "./ui";

interface CollectorProps {
  items: CollectorItem[];
  downloadDir: string;
  busy: boolean;
  onToggle: (id: string) => void;
  onRemove: (id: string) => void;
  onStart: () => void;
}

export function Collector({
  items,
  downloadDir,
  busy,
  onToggle,
  onRemove,
  onStart,
}: CollectorProps) {
  const selectedCount = items.filter((item) => item.selected).length;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="min-h-0 flex-1 overflow-y-auto rounded-2xl border border-line bg-surface/60 backdrop-blur-xl">
        {items.length === 0 ? (
          <EmptyState
            icon={<Inbox size={18} strokeWidth={1.8} />}
            title="Le collecteur est vide"
            hint="Activez le presse-papiers et copiez un lien, ou ajoutez une URL à la main. Les liens attendent ici avant le téléchargement."
          />
        ) : (
          <ul className="divide-y divide-line/60">
            {items.map((item) => (
              <li
                key={item.id}
                className="group flex items-center gap-3 px-4 py-2.5 transition-colors hover:bg-white/[0.02]"
              >
                <button
                  type="button"
                  role="checkbox"
                  aria-checked={item.selected}
                  aria-label={`Sélectionner ${item.filename}`}
                  onClick={() => onToggle(item.id)}
                  className={cx(
                    "grid h-[16px] w-[16px] shrink-0 place-items-center rounded-[5px] border transition-colors",
                    item.selected
                      ? "border-accent bg-accent text-[#0b0d12]"
                      : "border-[#333744] bg-transparent text-transparent hover:border-[#454b5c]",
                  )}
                >
                  <Check size={11} strokeWidth={3.2} />
                </button>

                <FileText size={15} strokeWidth={1.8} className="shrink-0 text-muted" />

                <div className="min-w-0 flex-1">
                  <p className="truncate text-[13px] leading-tight text-ink">
                    {item.filename}
                  </p>
                  <p className="mt-1 truncate text-[11px] leading-tight text-muted/70">
                    {item.url}
                  </p>
                </div>

                <Badge className="hidden sm:inline-flex">{item.host}</Badge>

                <IconButton
                  label="Retirer du collecteur"
                  onClick={() => onRemove(item.id)}
                  className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                >
                  <X size={14} />
                </IconButton>
              </li>
            ))}
          </ul>
        )}
      </div>

      <div className="flex items-center justify-between gap-4 rounded-2xl border border-line bg-surface/60 px-4 py-2.5 backdrop-blur-xl">
        <p className="truncate text-[11.5px] text-muted">
          {selectedCount === 0
            ? "Aucun lien sélectionné"
            : `${selectedCount} lien${selectedCount > 1 ? "s" : ""} sélectionné${selectedCount > 1 ? "s" : ""}`}
          <span className="px-1.5 text-line">·</span>
          <span className="text-muted/80">{basename(downloadDir)}</span>
        </p>

        <button
          type="button"
          onClick={onStart}
          disabled={selectedCount === 0 || busy}
          className="flex shrink-0 items-center gap-2 rounded-[10px] bg-accent px-3.5 py-1.5 text-[12.5px] font-medium text-[#0b0d12] transition-[opacity,transform] hover:opacity-90 active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-25"
        >
          Télécharger la sélection
        </button>
      </div>
    </div>
  );
}
