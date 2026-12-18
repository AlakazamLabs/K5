CREATE SCHEMA IF NOT EXISTS k2;
GRANT USAGE ON SCHEMA k2 TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.skin_uid() RETURNS uuid
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  locked uuid;
  setting text;
BEGIN
  BEGIN
    rel := 'pg_temp.k2_principal_lock'::regclass;
  EXCEPTION
    WHEN undefined_table OR invalid_schema_name THEN
      rel := NULL;
  END;
  IF rel IS NOT NULL AND EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND c.relowner = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = current_user)
  ) THEN
    SELECT l.id INTO locked FROM pg_temp.k2_principal_lock l LIMIT 1;
    IF FOUND THEN
      RETURN locked;
    END IF;
  END IF;
  BEGIN
    rel := 'pg_temp.k2_actor_lock'::regclass;
  EXCEPTION
    WHEN undefined_table OR invalid_schema_name THEN
      rel := NULL;
  END;
  IF rel IS NOT NULL AND EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND c.relowner = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = current_user)
  ) THEN
    SELECT l.principal INTO locked FROM pg_temp.k2_actor_lock l LIMIT 1;
    IF FOUND THEN
      RETURN locked;
    END IF;
  END IF;
  setting := nullif(current_setting('k2.skin_principal', true), '');
  IF setting IS NULL THEN
    RETURN NULL;
  END IF;
  IF EXISTS (
    SELECT 1
    FROM pg_catalog.pg_proc p, pg_catalog.aclexplode(p.proacl) a
    WHERE p.oid = pg_catalog.to_regprocedure('k2.set_principal(uuid)')
      AND a.privilege_type = 'EXECUTE'
      AND a.grantee <> 0
      AND a.grantee <> p.proowner
      AND pg_catalog.pg_has_role(session_user, a.grantee, 'USAGE')
  ) THEN
    RETURN setting::uuid;
  END IF;
  RETURN NULL;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.skin_uid() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.set_principal(p uuid) RETURNS void
LANGUAGE plpgsql
AS $k2fn$
BEGIN
  PERFORM set_config('k2.skin_principal', COALESCE(p::text, ''), true);
END;
$k2fn$;
REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;
CREATE OR REPLACE FUNCTION k2.clear_principal() RETURNS void
LANGUAGE sql
AS $k2fn$
  SELECT set_config('k2.skin_principal', '', true)
$k2fn$;
REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM PUBLIC;
CREATE OR REPLACE FUNCTION k2.principal_hygiene() RETURNS boolean
LANGUAGE sql
STABLE
AS $k2fn$
  SELECT coalesce(current_setting('k2.skin_principal', true), '') = ''
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.principal_hygiene() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.actor_info() RETURNS jsonb
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  info jsonb;
BEGIN
  BEGIN
    rel := 'pg_temp.k2_actor_lock'::regclass;
  EXCEPTION
    WHEN undefined_table OR invalid_schema_name THEN
      RETURN NULL;
  END;
  IF NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND c.relowner = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = current_user)
  ) THEN
    RETURN NULL;
  END IF;
  SELECT pg_catalog.jsonb_build_object(
           'kind', l.kind,
           'actor', l.actor,
           'principal', l.principal,
           'pass', l.pass,
           'workspace', l.workspace,
           'on_behalf_of', l.on_behalf_of)
    INTO info
    FROM pg_temp.k2_actor_lock l
    LIMIT 1;
  RETURN info;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor_info() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.actor_kind() RETURNS text
LANGUAGE sql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
  SELECT k2.actor_info() ->> 'kind'
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor_kind() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.actor() RETURNS text
LANGUAGE sql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
  SELECT k2.actor_info() ->> 'actor'
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.internal_table_ok() RETURNS boolean
LANGUAGE plpgsql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
BEGIN
  IF k2.skin_uid() IS NOT NULL THEN
    RAISE EXCEPTION 'permission denied for an internal table' USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN true;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.internal_table_ok() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.claims() RETURNS jsonb
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  c jsonb;
  sub text;
BEGIN
  BEGIN
    rel := 'pg_temp.k2_claims_lock'::regclass;
  EXCEPTION
    WHEN undefined_table OR invalid_schema_name THEN
      rel := NULL;
  END;
  IF rel IS NOT NULL AND EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND c.relowner = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = current_user)
  ) THEN
    SELECT l.claims INTO c FROM pg_temp.k2_claims_lock l LIMIT 1;
    IF FOUND THEN
      RETURN c;
    END IF;
  END IF;
  IF session_user::text = 'AUTHN' THEN
    c := nullif(current_setting('request.jwt.claims', true), '')::jsonb;
    sub := nullif(current_setting('request.jwt.claim.sub', true), '');
    IF sub IS NOT NULL THEN
      c := coalesce(c, '{}'::jsonb) || jsonb_build_object('sub', sub);
    END IF;
    RETURN c;
  END IF;
  RETURN NULL;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.claims() TO PUBLIC;
