import React, { useEffect, useState } from 'react';
import { X } from 'lucide-react';

interface ConfirmDialogProps {
  open: boolean;
  title: string;
  description: string;
  confirmLabel?: string;
  destructive?: boolean;
  busy?: boolean;
  requireReason?: boolean;
  reasonLabel?: string;
  reasonPlaceholder?: string;
  defaultReason?: string;
  showDuration?: boolean;
  durationLabel?: string;
  durationPlaceholder?: string;
  defaultDuration?: string;
  onCancel: () => void;
  onConfirm: (values: { reason: string; duration: string }) => void;
}

export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel = 'Confirm',
  destructive = true,
  busy = false,
  requireReason = false,
  reasonLabel = 'Reason',
  reasonPlaceholder = 'Enter reason for audit log...',
  defaultReason = '',
  showDuration = false,
  durationLabel = 'Duration',
  durationPlaceholder = 'e.g. 30m, 1h, 7d',
  defaultDuration = '1h',
  onCancel,
  onConfirm,
}: ConfirmDialogProps) {
  const [reason, setReason] = useState(defaultReason);
  const [duration, setDuration] = useState(defaultDuration);
  const [localError, setLocalError] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setReason(defaultReason);
      setDuration(defaultDuration);
      setLocalError(null);
    }
  }, [open, defaultReason, defaultDuration]);

  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape' && !busy) onCancel();
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, busy, onCancel]);

  if (!open) return null;

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (requireReason && !reason.trim()) {
      setLocalError('A reason is required for this action.');
      return;
    }
    if (showDuration && !duration.trim()) {
      setLocalError('Specify a valid duration (e.g. 30m, 1h, 7d).');
      return;
    }
    setLocalError(null);
    onConfirm({ reason: reason.trim(), duration: duration.trim() });
  }

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="confirm-dialog-title"
    >
      <div className="w-full max-w-md bg-[#121216] border border-[#2d2d36] rounded-[3px] shadow-2xl">
        <div className="flex items-center justify-between px-4 py-3 border-b border-[#24242b]">
          <h3 id="confirm-dialog-title" className="text-[13px] font-semibold text-zinc-100">
            {title}
          </h3>
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            aria-label="Close dialog"
            className="text-zinc-500 hover:text-zinc-200 cursor-pointer disabled:opacity-50"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="p-4 flex flex-col gap-3">
          <p className="text-[12.5px] text-zinc-400 leading-relaxed">{description}</p>

          {showDuration && (
            <label className="flex flex-col gap-1 text-[11.5px]">
              <span className="text-zinc-300 font-medium">{durationLabel}</span>
              <input
                type="text"
                value={duration}
                onChange={(e) => setDuration(e.target.value)}
                placeholder={durationPlaceholder}
                className="bg-[#0c0c0e] border border-[#2d2d36] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
              />
            </label>
          )}

          {(requireReason || reasonLabel !== '') && defaultReason !== undefined && (requireReason || showDuration || destructive) && (
            <label className="flex flex-col gap-1 text-[11.5px]">
              <span className="text-zinc-300 font-medium">
                {reasonLabel}
                {requireReason && <span className="text-red-400 ml-1">*</span>}
              </span>
              <input
                type="text"
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder={reasonPlaceholder}
                autoFocus
                className="bg-[#0c0c0e] border border-[#2d2d36] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
              />
            </label>
          )}

          {localError && (
            <div className="border border-red-900/70 bg-red-950/30 px-2.5 py-1.5 text-[11.5px] text-red-300 rounded-[2px]">
              {localError}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 pt-2 border-t border-[#24242b]">
            <button
              type="button"
              disabled={busy}
              onClick={onCancel}
              className="px-3 py-1.5 text-[12px] border border-[#2f2f39] bg-[#18181e] hover:border-zinc-500 text-zinc-300 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={busy}
              className={`px-3 py-1.5 text-[12px] font-medium rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap ${
                destructive
                  ? 'bg-red-700 hover:bg-red-600 text-white'
                  : 'bg-zinc-200 hover:bg-white text-zinc-950'
              }`}
            >
              {busy ? 'Working...' : confirmLabel}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
