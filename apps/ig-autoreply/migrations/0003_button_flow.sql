-- Flujo con botón (estilo ManyChat) y enlace configurable. NULL = heredar.
ALTER TABLE rules ADD COLUMN mode TEXT;              -- 'button' | 'direct'
ALTER TABLE rules ADD COLUMN intro_text TEXT;        -- primer mensaje, con el botón
ALTER TABLE rules ADD COLUMN button_text TEXT;       -- título del botón (máx. 20)
ALTER TABLE rules ADD COLUMN link_text TEXT;         -- segundo mensaje, con el enlace
ALTER TABLE rules ADD COLUMN link_button_text TEXT;  -- título del botón de descarga
ALTER TABLE rules ADD COLUMN link_url TEXT;
