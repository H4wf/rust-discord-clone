-- Store password hashes for local authentication.
--
-- Hashes use the PHC string format produced by the `argon2` crate
-- (Argon2id, salt included). Passwords are never stored or logged in plain
-- text. Existing rows keep the empty default and simply cannot log in until
-- they register or reset their credentials.

ALTER TABLE users ADD COLUMN password_hash TEXT NOT NULL DEFAULT '';