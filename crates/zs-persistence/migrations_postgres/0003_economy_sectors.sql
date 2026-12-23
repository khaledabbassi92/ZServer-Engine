-- Open-sector quarantine economy & inventory (PostgreSQL)

CREATE TABLE IF NOT EXISTS player_wallets (
    account_id UUID PRIMARY KEY NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    banked_cash BIGINT NOT NULL DEFAULT 250 CHECK (banked_cash >= 0),
    carried_cash BIGINT NOT NULL DEFAULT 0 CHECK (carried_cash >= 0),
    stash_slots INTEGER NOT NULL DEFAULT 32 CHECK (stash_slots >= 1),
    updated_at TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS currency_ledger (
    event_id UUID PRIMARY KEY NOT NULL,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    server_id TEXT NOT NULL,
    source TEXT NOT NULL,
    delta_banked BIGINT NOT NULL,
    delta_carried BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_currency_ledger_account ON currency_ledger(account_id, created_at);

CREATE TABLE IF NOT EXISTS player_items (
    instance_id UUID PRIMARY KEY NOT NULL,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    quantity INTEGER NOT NULL DEFAULT 1 CHECK (quantity >= 1),
    location TEXT NOT NULL CHECK (location IN ('bag', 'stash', 'equipped')),
    durability INTEGER NOT NULL DEFAULT 0,
    max_durability INTEGER NOT NULL DEFAULT 0,
    mods_json TEXT NOT NULL DEFAULT '[]',
    equipped_slot TEXT,
    updated_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_player_items_account ON player_items(account_id, location);

CREATE TABLE IF NOT EXISTS market_listings (
    listing_id UUID PRIMARY KEY NOT NULL,
    seller_account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    item_instance_id UUID NOT NULL UNIQUE REFERENCES player_items(instance_id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity >= 1),
    price_cash BIGINT NOT NULL CHECK (price_cash > 0),
    created_at TIMESTAMPTZ NOT NULL,
    sold_at TIMESTAMPTZ,
    buyer_account_id UUID,
    cancelled_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_market_active ON market_listings(sold_at, cancelled_at, created_at);

CREATE TABLE IF NOT EXISTS trade_offers (
    trade_id UUID PRIMARY KEY NOT NULL,
    from_account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    to_account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    offered_cash BIGINT NOT NULL DEFAULT 0 CHECK (offered_cash >= 0),
    requested_cash BIGINT NOT NULL DEFAULT 0 CHECK (requested_cash >= 0),
    offered_item_instance_id UUID,
    requested_item_instance_id UUID,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'accepted', 'declined', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL,
    resolved_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_trade_offers_to ON trade_offers(to_account_id, status);
