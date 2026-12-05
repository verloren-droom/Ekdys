/** Capture explicit @account tokens without matching part of an email or longer identifier. */
export function mentionedAccounts(text: string): string[] {
  return [...new Set(Array.from(mentionMatches(text), match => match[1]!))];
}

function mentionMatches(text: string) {
  return text.matchAll(/(?<![\p{L}\p{N}_@])@([0-9a-f]{32})(?![a-zA-Z0-9_])/gu);
}

export function mentionHighlights(text: string) {
  return Array.from(mentionMatches(text), match => {
    const start = Array.from(text.slice(0, match.index)).length;
    return { start, end: start + match[0].length };
  }).slice(0, 16);
}
