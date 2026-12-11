-- A guild's channel names are unique; direct-message channels (guild_id IS NULL)
-- are not covered by this index.

CREATE UNIQUE INDEX idx_channels_guild_name
    ON channels (guild_id, name)
    WHERE guild_id IS NOT NULL;