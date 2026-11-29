// name: Fire
// description: Flickering flames rising from the bottom of the tree.
// fps: 30
// duration: 15

fn pixel(led, t) {
    let n = fbm(led.x * 1.4, led.y * 1.4, led.z * 1.1 - t * 1.6);
    let level = clamp(1.15 - led.h * 1.25 + n * 0.55, 0.0, 1.0);
    heat(level * level)
}
