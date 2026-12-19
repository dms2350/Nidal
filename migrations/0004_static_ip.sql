-- v0.2.6: IP fija opcional en una red puente. La red física no la gestiona Nidal (networks.cidr y
-- networks.gateway están vacíos), así que el prefijo y la puerta de enlace van con la NIC.
ALTER TABLE nics ADD COLUMN prefix INTEGER;
ALTER TABLE nics ADD COLUMN gateway TEXT;
