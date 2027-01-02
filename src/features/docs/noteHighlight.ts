const squash = (text: string) => text.replace(/\s+/g, "");

/**
 * Which pieces of a page's text a quote runs over. Spaces are ignored, because a
 * PDF splits text into pieces that don't keep them.
 */
export function piecesWith(pieces: string[], quote: string): number[] {
  const wanted = squash(quote);
  if (!wanted) return [];
  let all = "";
  const owner: number[] = [];
  pieces.forEach((piece, index) => {
    const text = squash(piece);
    all += text;
    for (let i = 0; i < text.length; i += 1) owner.push(index);
  });
  const at = all.indexOf(wanted);
  return at < 0 ? [] : [...new Set(owner.slice(at, at + wanted.length))];
}
