// 只接受显式的 HTTP(S) 绝对地址。不以邮件内的 <base> 或应用自己的地址补全。
export function publicMailUrl(value: string | null): string | null {
  if (!value || value.length > 4096 || !/^https?:\/\/[^/?#@]+(?:[/?#]|$)/i.test(value) ||
    /[\\\s\u0000-\u0020\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(value)) return null;
  try {
    const u = new URL(value);
    if (!u.hostname || u.username || u.password || u.href.length > 4096) return null;
    return u.href;
  } catch { return null; }
}
