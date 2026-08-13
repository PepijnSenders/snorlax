#!/usr/bin/env bash
# Create (or recreate) the throwaway Postgres snorlax's write tests run against.
#
# Nothing here is precious: it exists so an armed UPDATE has somewhere to land that is not a
# database anyone cares about. Never point write tests at a real one.
set -euo pipefail

NAME=${NAME:-snorlax-scratch}
PORT=${PORT:-55432}
PASSWORD=${PASSWORD:-snorlax}
IMAGE=${IMAGE:-postgres:18}

docker rm -f "$NAME" >/dev/null 2>&1 || true
docker run -d --name "$NAME" \
  -e POSTGRES_PASSWORD="$PASSWORD" \
  -e POSTGRES_DB=scratch \
  -p "$PORT":5432 \
  "$IMAGE" >/dev/null

printf 'waiting for postgres'
until docker exec "$NAME" pg_isready -U postgres >/dev/null 2>&1; do
  printf '.'
  sleep 1
done
echo

docker exec -i "$NAME" psql -U postgres -d scratch -q <<'SQL'
CREATE TABLE organizations (
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  name       text NOT NULL,
  slug       text UNIQUE NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE commits (
  id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  organization_id uuid NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  author_email    text NOT NULL,
  subject         text NOT NULL,
  committed_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ON commits (organization_id, committed_at);

CREATE TABLE sessions (
  id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  organization_id uuid NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
  title           text,
  status          text NOT NULL DEFAULT 'active',
  created_at      timestamptz NOT NULL DEFAULT now()
);

INSERT INTO organizations (name, slug) VALUES
  ('Acme Robotics', 'acme-robotics'),
  ('Initech', 'initech'),
  ('Globex Corporation', 'globex');

INSERT INTO commits (organization_id, author_email, subject, committed_at)
SELECT o.id,
       (ARRAY['alice@example.com','bob@example.com','carol@example.com'])[1 + (i % 3)],
       'commit ' || i,
       now() - (i || ' hours')::interval
FROM organizations o, generate_series(1, 40) i;

INSERT INTO sessions (organization_id, title, status, created_at)
SELECT o.id,
       'session ' || i,
       (ARRAY['active','idle','completed'])[1 + (i % 3)],
       now() - (i || ' hours')::interval
FROM organizations o, generate_series(1, 15) i;
SQL

echo "ready: postgresql://postgres:$PASSWORD@127.0.0.1:$PORT/scratch"
echo "add it to ~/.config/snorlax/config.toml as [profiles.scratch], then: snorlax scratch"
