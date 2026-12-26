import React, { useCallback, useEffect, useState } from 'react';
import { dispatchServerCommand, fetchAdminEconomy } from '../../api/client';
import type { AdminEconomyResponse } from '../../types/aegis';
import { Notice } from '../ui/Notice';

interface EconomyPageProps {
  onRefresh?: () => Promise<void>;
}

function fmtCash(n: number): string {
  return `$${n.toLocaleString()}`;
}

export function EconomyPage({ onRefresh }: EconomyPageProps) {
  const [data, setData] = useState<AdminEconomyResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null);

  const [username, setUsername] = useState('');
  const [cashMode, setCashMode] = useState<'give' | 'take' | 'set'>('give');
  const [amount, setAmount] = useState('500');
  const [bucket, setBucket] = useState<'banked' | 'carried'>('banked');
  const [itemUser, setItemUser] = useState('');
  const [itemId, setItemId] = useState('');
  const [itemQty, setItemQty] = useState('1');
  const [itemDest, setItemDest] = useState<'stash' | 'bag'>('stash');
  const [itemNotice, setItemNotice] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const loadEconomy = useCallback(async () => {
    try {
      const res = await fetchAdminEconomy();
      setData(res);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to load economy data.');
    }
  }, []);

  useEffect(() => {
    void loadEconomy();
    const timer = window.setInterval(() => {
      void loadEconomy();
    }, 15000);
    return () => window.clearInterval(timer);
  }, [loadEconomy]);

  async function handleGiveCash(e: React.FormEvent) {
    e.preventDefault();
    setNotice(null);
    const cleanUser = username.trim();
    const trimmedAmount = amount.trim();
    if (!cleanUser) {
      setNotice({ tone: 'error', text: 'Enter a player username.' });
      return;
    }

    let cmd = '';
    if (cashMode === 'take' && trimmedAmount.toLowerCase() === 'all') {
      cmd = `/economy take ${cleanUser} all ${bucket}`;
    } else {
      const parsedAmount = Number(trimmedAmount);
      if (cashMode === 'set') {
        if (!Number.isInteger(parsedAmount) || parsedAmount < 0) {
          setNotice({ tone: 'error', text: 'Enter a non-negative integer amount.' });
          return;
        }
        cmd = `/economy set ${cleanUser} ${parsedAmount} ${bucket}`;
      } else if (cashMode === 'take') {
        if (!Number.isInteger(parsedAmount) || parsedAmount <= 0) {
          setNotice({ tone: 'error', text: 'Enter a positive integer amount (or "all").' });
          return;
        }
        cmd = `/economy take ${cleanUser} ${parsedAmount} ${bucket}`;
      } else {
        if (!Number.isInteger(parsedAmount) || parsedAmount === 0) {
          setNotice({ tone: 'error', text: 'Enter a non-zero integer amount.' });
          return;
        }
        cmd = `/economy give ${cleanUser} ${parsedAmount} ${bucket}`;
      }
    }

    setBusy(true);
    try {
      const res = await dispatchServerCommand(cmd);
      setNotice({
        tone: res.ok ? 'ok' : 'error',
        text: res.lines.join(' ') || (res.ok ? 'Cash updated.' : 'Command failed.'),
      });
      await loadEconomy();
      if (onRefresh) await onRefresh();
    } catch (err) {
      setNotice({
        tone: 'error',
        text: err instanceof Error ? err.message : 'Failed to adjust currency.',
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleGrantItem(e: React.FormEvent) {
    e.preventDefault();
    setItemNotice(null);
    const cleanUser = itemUser.trim();
    const cleanItem = itemId.trim().toUpperCase();
    const qty = Number(itemQty);
    if (!cleanUser || !cleanItem) {
      setItemNotice({ tone: 'error', text: 'Enter both username and item ID.' });
      return;
    }
    if (!Number.isInteger(qty) || qty < 1 || qty > 50) {
      setItemNotice({ tone: 'error', text: 'Quantity must be an integer between 1 and 50.' });
      return;
    }
    setBusy(true);
    try {
      const res = await dispatchServerCommand(`/economy item give ${cleanUser} ${cleanItem} ${qty} ${itemDest}`);
      setItemNotice({
        tone: res.ok ? 'ok' : 'error',
        text: res.lines.join(' ') || (res.ok ? 'Item granted.' : 'Command failed.'),
      });
      await loadEconomy();
      if (onRefresh) await onRefresh();
    } catch (err) {
      setItemNotice({
        tone: 'error',
        text: err instanceof Error ? err.message : 'Failed to grant item.',
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleCancelListing(listingId: string) {
    setBusy(true);
    setNotice(null);
    try {
      const res = await dispatchServerCommand(`/economy market cancel ${listingId.slice(0, 8)}`);
      setNotice({
        tone: res.ok ? 'ok' : 'error',
        text: res.lines.join(' ') || (res.ok ? 'Listing cancelled.' : 'Cancel failed.'),
      });
      await loadEconomy();
      if (onRefresh) await onRefresh();
    } catch (err) {
      setNotice({
        tone: 'error',
        text: err instanceof Error ? err.message : 'Failed to cancel listing.',
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleSwitchSector(presetId: string) {
    setNotice(null);
    setBusy(true);
    try {
      const res = await dispatchServerCommand(`/sector set ${presetId}`);
      setNotice({
        tone: res.ok ? 'ok' : 'error',
        text: res.lines.join(' ') || (res.ok ? `Switched to ${presetId}.` : 'Failed to switch sector.'),
      });
      await loadEconomy();
      if (onRefresh) await onRefresh();
    } catch (err) {
      setNotice({
        tone: 'error',
        text: err instanceof Error ? err.message : 'Failed to switch sector.',
      });
    } finally {
      setBusy(false);
    }
  }

  const ov = data?.overview;
  const sector = data?.sector;
  const sectors = data?.sectors ?? [];
  const listings = data?.open_listings ?? [];

  return (
    <div className="flex flex-col gap-4">
      {error && (
        <Notice tone="error" title="Economy API error">
          {error}
        </Notice>
      )}

      {/* Sector rules strip */}
      {sector && (
        <div className="grid grid-cols-2 md:grid-cols-6 border border-[#24242b] bg-[#121216] divide-y md:divide-y-0 md:divide-x divide-[#24242b]">
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Zone</div>
            <div className="text-[12.5px] font-mono text-zinc-100 mt-0.5">
              {sector.safe_zone ? 'Safe Zone' : 'Quarantine'}
            </div>
          </div>
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Tier</div>
            <div className="text-[12.5px] font-mono tabular-nums text-zinc-100 mt-0.5">
              T{sector.sector_tier}
            </div>
          </div>
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Loot Mult</div>
            <div className="text-[12.5px] font-mono tabular-nums text-zinc-100 mt-0.5">
              {sector.loot_multiplier.toFixed(2)}x
            </div>
          </div>
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Death Loss (Bank Safe)</div>
            <div className="text-[12px] font-mono text-zinc-200 mt-0.5 truncate">
              {Math.round((sector.death_carried_loss_pct ?? 0.4) * 100)}% cash / {Math.round((sector.death_bag_loss_pct ?? 0.35) * 100)}% bag
            </div>
          </div>
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Crates</div>
            <div className="text-[12.5px] font-mono text-zinc-200 mt-0.5">
              {sector.supply_crates_enabled ? 'ON' : 'OFF'}
            </div>
          </div>
          <div className="px-3.5 py-2.5">
            <div className="text-[10.5px] text-zinc-500">Trade / Market</div>
            <div className="text-[12.5px] font-mono text-zinc-200 mt-0.5">
              {sector.allow_trade ? 'ON' : 'OFF'} / {sector.allow_market ? 'ON' : 'OFF'}
            </div>
          </div>
        </div>
      )}

      {/* Aggregate metrics strip */}
      <div className="grid grid-cols-2 md:grid-cols-6 border border-[#24242b] bg-[#121216] divide-y md:divide-y-0 md:divide-x divide-[#24242b]">
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Wallets</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {ov ? ov.wallets_count.toLocaleString() : '—'}
          </div>
        </div>
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Banked Cash</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-emerald-400 mt-0.5">
            {ov ? fmtCash(ov.total_banked_cash) : '—'}
          </div>
        </div>
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Carried Cash</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-amber-400 mt-0.5">
            {ov ? fmtCash(ov.total_carried_cash) : '—'}
          </div>
        </div>
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Total Items</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {ov ? ov.total_items.toLocaleString() : '—'}
          </div>
        </div>
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Market Listings</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {ov ? ov.open_market_listings.toLocaleString() : '—'}
          </div>
        </div>
        <div className="px-3.5 py-3">
          <div className="text-[11px] text-zinc-500">Pending Trades</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {ov ? ov.pending_trades.toLocaleString() : '—'}
          </div>
        </div>
      </div>

      {/* Open Sectors directory & live switcher */}
      {sectors.length > 0 && (
        <section className="border border-[#24242b] bg-[#121216]">
          <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between gap-2">
            <h2 className="text-[12px] font-semibold text-zinc-200">
              Open Sectors ({sectors.length})
            </h2>
            <span className="text-[11px] font-mono text-zinc-500">
              Open Sector
              {sector?.market_fee_pct !== undefined ? ` · Market Fee: ${Math.round(sector.market_fee_pct * 100)}%` : ''}
            </span>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-left border-collapse text-[12px]">
              <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500">
                <tr>
                  <th className="px-3.5 py-2 font-medium">Sector Preset</th>
                  <th className="px-3 py-2 font-medium">Zone</th>
                  <th className="px-3 py-2 font-medium text-right">Tier</th>
                  <th className="px-3 py-2 font-medium text-right">Loot</th>
                  <th className="px-3 py-2 font-medium text-right">Death Loss</th>
                  <th className="px-3 py-2 font-medium">Entry Key</th>
                  <th className="px-3.5 py-2 font-medium text-right">Action</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[#1d1d23]">
                {sectors.map((s) => {
                  const isActive = sector?.sector_preset_id === s.id;
                  return (
                    <tr key={s.id} className="hover:bg-[#17171d]">
                      <td className="px-3.5 py-2">
                        <div className="font-mono text-[11.5px] text-zinc-200">{s.id}</div>
                        <div className="text-[10.5px] text-zinc-500 truncate max-w-[260px]">
                          {s.display_name}
                        </div>
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-zinc-300">
                        {s.zone_kind === 'safe_zone' ? 'Safe Zone' : 'Quarantine'}
                      </td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                        T{s.tier}
                      </td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-emerald-400">
                        {s.loot_multiplier.toFixed(2)}x
                      </td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-amber-400">
                        {Math.round((s.death_carried_loss_pct ?? sector?.death_carried_loss_pct ?? 0.4) * 100)}%
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-zinc-400">
                        {s.entry_key_item_id ?? 'None'}
                      </td>
                      <td className="px-3.5 py-2 text-right">
                        {isActive ? (
                          <span className="text-[10.5px] font-mono text-emerald-400">ACTIVE</span>
                        ) : (
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => void handleSwitchSector(s.id)}
                            className="px-2.5 py-1 border border-[#32323c] bg-[#18181e] hover:border-red-600 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                          >
                            Switch
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>
      )}

      {/* Main two-column area */}
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-4 items-start">
        {/* Left column: Cash & Item controls */}
        <div className="xl:col-span-4 flex flex-col gap-4">
          <section className="border border-[#24242b] bg-[#121216]">
            <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between gap-2">
              <h2 className="text-[12px] font-semibold text-zinc-200">Cash Adjust</h2>
              <div className="flex border border-[#2a2a33] rounded-[2px] overflow-hidden text-[10.5px] font-mono">
                {(['give', 'take', 'set'] as const).map((mode) => (
                  <button
                    key={mode}
                    type="button"
                    onClick={() => setCashMode(mode)}
                    className={`px-2 py-0.5 uppercase cursor-pointer transition-colors ${
                      cashMode === mode
                        ? 'bg-red-700 text-white'
                        : 'bg-[#0c0c0e] text-zinc-400 hover:text-zinc-200'
                    }`}
                  >
                    {mode}
                  </button>
                ))}
              </div>
            </div>
            <form onSubmit={(e) => void handleGiveCash(e)} className="p-3.5 flex flex-col gap-3">
              <label className="flex flex-col gap-1 text-[11.5px]">
                <span className="text-zinc-400">Username</span>
                <input
                  type="text"
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  placeholder="Player username"
                  className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
                />
              </label>
              <div className="grid grid-cols-2 gap-2.5">
                <label className="flex flex-col gap-1 text-[11.5px]">
                  <span className="text-zinc-400">
                    {cashMode === 'take' ? 'Amount (or all)' : cashMode === 'set' ? 'Exact Balance' : 'Amount (+/-)'}
                  </span>
                  <input
                    type="text"
                    inputMode={cashMode === 'take' ? 'text' : 'numeric'}
                    value={amount}
                    onChange={(e) => setAmount(e.target.value)}
                    placeholder={cashMode === 'take' ? '500 or all' : '500'}
                    className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono tabular-nums text-zinc-100 rounded-[2px]"
                  />
                </label>
                <label className="flex flex-col gap-1 text-[11.5px]">
                  <span className="text-zinc-400">Bucket</span>
                  <select
                    value={bucket}
                    onChange={(e) => setBucket(e.target.value as 'banked' | 'carried')}
                    className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
                  >
                    <option value="banked">Banked</option>
                    <option value="carried">Carried</option>
                  </select>
                </label>
              </div>
              <button
                type="submit"
                disabled={busy}
                className="w-full py-1.5 bg-red-700 hover:bg-red-600 disabled:opacity-50 text-white text-[12px] font-medium rounded-[2px] cursor-pointer transition-colors"
              >
                {busy
                  ? 'Applying...'
                  : cashMode === 'take'
                    ? 'Reduce Cash'
                    : cashMode === 'set'
                      ? 'Set Balance'
                      : 'Give / Adjust Cash'}
              </button>
              {notice && (
                <Notice tone={notice.tone === 'ok' ? 'ok' : 'error'}>{notice.text}</Notice>
              )}
            </form>
          </section>

          <section className="border border-[#24242b] bg-[#121216]">
            <div className="px-3.5 py-2.5 border-b border-[#24242b]">
              <h2 className="text-[12px] font-semibold text-zinc-200">Grant Item</h2>
            </div>
            <form onSubmit={(e) => void handleGrantItem(e)} className="p-3.5 flex flex-col gap-3">
              <label className="flex flex-col gap-1 text-[11.5px]">
                <span className="text-zinc-400">Username</span>
                <input
                  type="text"
                  value={itemUser}
                  onChange={(e) => setItemUser(e.target.value)}
                  placeholder="Player username"
                  className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
                />
              </label>
              <label className="flex flex-col gap-1 text-[11.5px]">
                <span className="text-zinc-400">Item ID</span>
                <input
                  type="text"
                  value={itemId}
                  onChange={(e) => setItemId(e.target.value)}
                  placeholder="e.g. MEDKIT"
                  className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
                />
              </label>
              <div className="grid grid-cols-2 gap-2.5">
                <label className="flex flex-col gap-1 text-[11.5px]">
                  <span className="text-zinc-400">Qty (1–50)</span>
                  <input
                    type="number"
                    min={1}
                    max={50}
                    step={1}
                    value={itemQty}
                    onChange={(e) => setItemQty(e.target.value)}
                    className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono tabular-nums text-zinc-100 rounded-[2px]"
                  />
                </label>
                <label className="flex flex-col gap-1 text-[11.5px]">
                  <span className="text-zinc-400">Destination</span>
                  <select
                    value={itemDest}
                    onChange={(e) => setItemDest(e.target.value as 'stash' | 'bag')}
                    className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-2 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
                  >
                    <option value="stash">Stash</option>
                    <option value="bag">Bag</option>
                  </select>
                </label>
              </div>
              <button
                type="submit"
                disabled={busy}
                className="w-full py-1.5 border border-[#32323c] bg-[#18181e] hover:border-red-600 disabled:opacity-50 text-zinc-100 text-[12px] font-medium rounded-[2px] cursor-pointer transition-colors"
              >
                {busy ? 'Granting...' : 'Grant Item'}
              </button>
              {itemNotice && (
                <Notice tone={itemNotice.tone === 'ok' ? 'ok' : 'error'}>{itemNotice.text}</Notice>
              )}
            </form>
          </section>
        </div>

        {/* Open Market Listings */}
        <section className="xl:col-span-8 border border-[#24242b] bg-[#121216]">
          <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between">
            <h2 className="text-[12px] font-semibold text-zinc-200">
              Open Market Listings ({listings.length})
            </h2>
            <button
              type="button"
              onClick={() => void loadEconomy()}
              className="text-[11px] text-zinc-400 hover:text-zinc-200 cursor-pointer"
            >
              Reload
            </button>
          </div>
          {listings.length === 0 ? (
            <div className="px-3.5 py-8 text-[12px] text-zinc-500 text-center">
              No open flea-market listings right now.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left border-collapse text-[12px]">
                <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500">
                  <tr>
                    <th className="px-3.5 py-2 font-medium">Listing</th>
                    <th className="px-3 py-2 font-medium">Item</th>
                    <th className="px-3 py-2 font-medium text-right">Qty</th>
                    <th className="px-3 py-2 font-medium text-right">Price</th>
                    <th className="px-3 py-2 font-medium">Seller</th>
                    <th className="px-3.5 py-2 font-medium text-right">Action</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#1d1d23]">
                  {listings.map((l) => (
                    <tr key={l.listing_id} className="hover:bg-[#17171d]">
                      <td className="px-3.5 py-2 font-mono text-[11px] text-zinc-500">
                        {l.listing_id.slice(0, 8)}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11.5px] text-zinc-200">
                        {l.item_id}
                      </td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                        {l.quantity}
                      </td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-emerald-400">
                        {fmtCash(l.price_cash)}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-zinc-500">
                        {l.seller_account_id.slice(0, 8)}
                      </td>
                      <td className="px-3.5 py-2 text-right">
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void handleCancelListing(l.listing_id)}
                          className="px-2 py-0.5 border border-[#32323c] bg-[#18181e] hover:border-red-600 text-[10.5px] text-zinc-300 hover:text-red-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                        >
                          Cancel
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
