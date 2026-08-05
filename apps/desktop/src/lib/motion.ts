type MotionKeyframes = Record<string, string[] | number[]>;

interface MotionOptions {
  duration?: number;
  delay?: number;
  ease?: [number, number, number, number];
}

const PRODUCT_EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];

function shouldReduceMotion(): boolean {
  return (
    document.documentElement.dataset.reduceMotion === "true" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export async function animateProductState(
  target: Element | null,
  keyframes: MotionKeyframes,
  options: MotionOptions = {},
): Promise<void> {
  if (!target || shouldReduceMotion()) return;
  const { animate } = await import("motion/mini");
  await animate(target, keyframes, {
    duration: options.duration ?? 0.18,
    delay: options.delay,
    ease: options.ease ?? PRODUCT_EASE,
  }).finished;
}

export async function animateProductList(
  targets: Element[],
  keyframes: MotionKeyframes,
  options: MotionOptions = {},
): Promise<void> {
  if (targets.length === 0 || shouldReduceMotion()) return;
  const step = options.delay ?? 0.035;
  await Promise.all(
    targets.map((target, index) =>
      animateProductState(target, keyframes, {
        ...options,
        delay: step * index,
      }),
    ),
  );
}

export function motionIsReduced(): boolean {
  return shouldReduceMotion();
}
