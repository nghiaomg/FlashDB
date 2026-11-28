const REDACTED = '[redacted]'.toUpperCase();

export function sanitizeLogText(input: string): string {
  if (typeof input !== 'string' || input.length === 0) return '';

  let out = input;

  out = out.replace(
    /([a-z][a-z0-9+.-]*:\/\/)([^\s/@]+)(?::[^\s/@]*)?@/gi,
    (_match, scheme: string): string => `${scheme}${REDACTED}@`
  );

  out = out.replace(
    /\b(password|identified\s+by)(\s*=?\s*)('(?:[^']|'')*')/gi,
    (_match, label: string, separator: string): string =>
      `${label}${separator}'${REDACTED}'`
  );

  out = out.replace(
    /\bpassword(\s*=\s*)([^\s,;)'"]+)/gi,
    (_match, separator: string): string => `password${separator}${REDACTED}`
  );

  out = out.replace(
    /(\bauth\b\s+)("(?:[^"\\]|\\.)*"|[^\s]+)/gi,
    (_match, prefix: string): string => `${prefix}${REDACTED}`
  );

  return out;
}
