# Plugin runtime update
- Enabled skills are ranked locally by name, description and explicit slash commands; up to three instructions per request, no extra model call. Uninstalled and disabled skills are excluded. This is heuristic routing, not semantic tool calling.
- Main chat, planner, editor and Dot receive request-specific instructions. Personal chat can request native public web search/read actions using the existing approval and multi-step pipeline. Other parsed desktop actions are blocked in personal chat. Existing policies and approval settings remain in force.
- The /web plugin now shares the existing public URL fetch backend, rather than a separate unrestricted HTTP request.
- MCP settings remain external CLI configurations; this update does not implement a provider-independent MCP client, OAuth connectors or verified tool discovery. Native Tauri build and live provider tests were not performed.
- Tests: node tests/ui.cjs; node tests/plugins-router.cjs.

## On-demand skill loading
The main chat now includes metadata for enabled skills not already selected or loaded in the current turn. The model can request `skill_load` by exact ID. The local runtime checks installation and enabled state, returns up to 4500 characters, and uses the existing action continuation loop. A maximum of three requests per step applies; repeated successful loads in a turn are blocked. Existing personal-chat restrictions on desktop actions remain. No independent MCP transport, native provider function calling or universal OAuth was added; live model and native builds remain untested.
