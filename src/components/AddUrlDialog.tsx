import { useEffect, useRef, useState } from "react";
import { Link2 } from "lucide-react";
import { parseUrls } from "../lib/format";

interface AddUrlDialogProps {
  open: boolean;
  onClose: () => void;
  onSubmit: (urls: string[]) => void;
}

export function AddUrlDialog({ open, onClose, onSubmit }: AddUrlDialogProps) {
  const [value, setValue] = useState("");
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (!open) return;
    setValue("");
    const id = window.setTimeout(() => textareaRef.current?.focus(), 30);
    return () => window.clearTimeout(id);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  const urls = parseUrls(value);
  const submit = () => {
    if (urls.length === 0) return;
    onSubmit(urls);
    onClose();
  };

  return (
    <div
      className="siphon-fade fixed inset-0 z-50 grid place-items-center bg-black/45 backdrop-blur-[2px]"
      onMouseDown={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Ajouter des liens"
        onMouseDown={(event) => event.stopPropagation()}
        className="siphon-in w-[540px] rounded-2xl border border-line bg-surface p-4 shadow-[0_30px_80px_rgba(0,0,0,0.6)]"
      >
        <div className="flex items-center gap-2 pb-3">
          <Link2 size={14} className="text-muted" />
          <h2 className="text-[13px] font-medium text-ink">Ajouter des liens</h2>
          <span className="text-[11px] text-muted">un par ligne</span>
        </div>

        <textarea
          ref={textareaRef}
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === "Enter") submit();
          }}
          spellCheck={false}
          placeholder={"https://exemple.com/fichier.zip\nhttps://exemple.com/video.mkv"}
          className="h-[124px] w-full resize-none rounded-xl border border-line bg-base/70 p-3 font-mono text-[12px] leading-relaxed text-ink placeholder:text-muted/40 focus:border-accent/40 focus:outline-none"
        />

        <div className="flex items-center justify-between pt-3">
          <span className="text-[11px] text-muted">
            {urls.length === 0
              ? "Aucune URL valide"
              : `${urls.length} lien${urls.length > 1 ? "s" : ""} prêt${urls.length > 1 ? "s" : ""}`}
          </span>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-[10px] border border-line px-3 py-1.5 text-[12px] text-muted transition-colors hover:bg-white/[0.04] hover:text-ink"
            >
              Annuler
            </button>
            <button
              type="button"
              onClick={submit}
              disabled={urls.length === 0}
              className="rounded-[10px] bg-accent px-3 py-1.5 text-[12px] font-medium text-[#0b0d12] transition-opacity hover:opacity-90 disabled:opacity-25"
            >
              Ajouter au collecteur
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
