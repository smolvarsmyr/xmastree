// name: Galaxy
// description: Glowing spiral arms rotate slowly around the trunk.
// fps: 30
// duration: 20

let arms = 2.0;

fn pixel(led, t) {
    let swirl = fract(led.a * arms + led.r * 0.8 + led.h * 0.5 - t * 0.12);
    let arm = smoothstep(0.35, 0.0, (swirl - 0.5).abs());
    let core = smoothstep(0.6, 0.0, led.r);
    hsv(0.62 + 0.15 * led.h, 0.75, arm * 0.9 + core * 0.3 + 0.03)
}
