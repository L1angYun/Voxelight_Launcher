/**
 * What an AI service answered, as the player reads it: the request id some
 * services add for their own support is left out.
 */
export function serviceWords(message: string): string {
  return message.replace(/\s*[([]\s*request[ _-]?id\s*[:=][^)\]]*[)\]]/gi, "").trim();
}
