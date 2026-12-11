// 备份密码的强度提示。纯函数，不依赖界面，Node 测试直接引用（tests/backup.test.mjs）。
// 后端只强制至少 10 个字符（crates/core/src/backup.rs 的 check_password），这里的分级只用来提示。

/** 备份密码最少这么多个字符，和后端一致：按码点计，一个汉字算一个 */
export const PASSWORD_MIN_CHARS = 10;

export interface PasswordStrength {
  /** 字符数（按码点计） */
  chars: number;
  /** 不到 10 个字符 */
  tooShort: boolean;
  /** 0 太短，1 弱，2 一般，3 强 */
  level: 0 | 1 | 2 | 3;
}

/** 常见的连续串：数字、字母表、键盘上的几排。正着倒着、从哪里开始都算 */
const SEQUENCES = ["0123456789", "abcdefghijklmnopqrstuvwxyz", "qwertyuiop", "asdfghjkl", "zxcvbnm"];

/** 由连续串里接连的字符组成（走到头接着从头开始），例如 1234567890、7890123456、qwertyuiopqw */
function followsSequence(text: string[], sequence: string[]): boolean {
  let at = sequence.indexOf(text[0]);
  if (at < 0) return false;
  for (const char of text.slice(1)) {
    at = (at + 1) % sequence.length;
    if (sequence[at] !== char) return false;
  }
  return true;
}

/** 全是同一个字符，或者是常见的连续串 */
function predictable(points: string[]): boolean {
  if (points.every((char) => char === points[0])) return true;
  return SEQUENCES.some((sequence) => {
    const forward = [...sequence];
    return followsSequence(points, forward) || followsSequence(points, [...forward].reverse());
  });
}

/** 字符种类：小写、大写、数字、其他（符号、空格、汉字等） */
function kinds(password: string): number {
  return [/[a-z]/, /[A-Z]/, /[0-9]/, /[^a-zA-Z0-9]/].filter((pattern) => pattern.test(password)).length;
}

/**
 * 分级：少于 10 个字符为太短；全是同一个字符或常见连续串算弱；
 * 不少于 16 个字符且有 2 类以上，或者不少于 12 个字符且有 3 类以上为强；不少于 12 个字符或有 3 类以上为一般；其余为弱。
 */
export function passwordStrength(password: string): PasswordStrength {
  const points = [...password];
  const chars = points.length;
  if (chars < PASSWORD_MIN_CHARS) return { chars, tooShort: true, level: 0 };
  if (predictable([...password.toLowerCase()])) return { chars, tooShort: false, level: 1 };
  const variety = kinds(password);
  const level = (chars >= 16 && variety >= 2) || (chars >= 12 && variety >= 3) ? 3 : chars >= 12 || variety >= 3 ? 2 : 1;
  return { chars, tooShort: false, level };
}
