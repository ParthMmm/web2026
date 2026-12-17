const fold = (text: string): string =>
  text
    .normalize("NFD")
    .replaceAll(/\p{Diacritic}/gu, "")
    .toLowerCase();

/** Orders two names without case or accents, by UTF-16 code unit after
    folding, so the order does not depend on the process locale. */
export const compareText = (a: string, b: string): number => {
  const left = fold(a);
  const right = fold(b);

  return Number(left > right) - Number(left < right);
};
