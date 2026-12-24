# Prism 6.0.2 — Plugins update

120 catalog entries, including 27 MCP manifests. New skills are prompt-based and do not impersonate external integrations. Categories and counts are calculated from the catalog. Search supports names, descriptions, IDs and slash commands. Quick skill packs skip already installed items. External MCP import is explicit; imported servers start disabled. Missing credentials prevent activation. Native installation failures no longer report success. Invalid existing JSON configurations are not overwritten during MCP sync. Existing non-Prism JSON MCP entries are preserved.

External MCP packages, OAuth credentials and native Tauri compilation were not verified in this environment. MCP manifests are configurations rather than verified connections. Browser UI tests use mocked local storage and do not contact external services.
