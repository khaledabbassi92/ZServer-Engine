import React from 'react';
import { X } from 'lucide-react';

interface NoticeProps {
  tone?: 'error' | 'warn' | 'info' | 'ok';
  title?: string;
  children: React.ReactNode;
  onDismiss?: () => void;
}

const TONE_CLASSES: Record<NonNullable<NoticeProps['tone']>, string> = {
  error: 'border-red-900/80 bg-red-950/30 text-red-200',
  warn: 'border-amber-900/70 bg-amber-950/25 text-amber-200',
  info: 'border-[#2c2c35] bg-[#141418] text-zinc-300',
  ok: 'border-emerald-900/70 bg-emerald-950/20 text-emerald-200',
};

export function Notice({ tone = 'info', title, children, onDismiss }: NoticeProps) {
  return (
    <div
      className={`border rounded-[2px] px-3 py-2 text-[12px] flex items-start justify-between gap-3 ${TONE_CLASSES[tone]}`}
    >
      <div className="min-w-0 flex-1">
        {title && <div className="font-semibold mb-0.5 text-[12px]">{title}</div>}
        <div className="text-[12px] leading-relaxed break-words">{children}</div>
      </div>
      {onDismiss && (
        <button
          type="button"
          onClick={onDismiss}
          aria-label="Dismiss"
          className="text-zinc-500 hover:text-zinc-200 cursor-pointer shrink-0 mt-0.5"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      )}
    </div>
  );
}
