-- Per-member selection survives session renewal. Holder labels and bank identifiers
-- are encrypted together. The catalogue contains no balances or credentials.
CREATE TABLE cic_account_selection (
    member_id BIGINT NOT NULL REFERENCES family_member(id) ON DELETE CASCADE,
    bank VARCHAR(20) NOT NULL,
    encrypted_selection TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT pk_cic_account_selection PRIMARY KEY (member_id, bank),
    CONSTRAINT ck_cic_account_selection_bank CHECK (bank IN ('CIC', 'CREDIT_MUTUEL'))
);
