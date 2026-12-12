/** How a prompt written by the launcher names an instance.
 *
 * Instance names and folder names come from packs and other launchers, and a
 * prompt is sent, and sent again with every later message, as the user's own
 * words. Only a plain identifier goes in; the assistant reads the name itself
 * from its tools, where it counts as data. */
export function assistantTarget(id?: string | null): string {
  return id && /^[A-Za-z0-9][A-Za-z0-9._+-]{0,95}$/.test(id) ? `instanceId "${id}"` : "Minecraft";
}
