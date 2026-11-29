// name: Plasma
// description: Slowly morphing clouds of colour made from 3D noise.
// fps: 30
// duration: 20

fn pixel(led, t) {
    let n = noise(led.x * 0.9, led.y * 0.9, led.z * 0.6 + t * 0.25);
    let m = noise(led.x * 1.7 + 10.0, led.z * 1.1, t * 0.4);
    hsv(0.5 * n + 0.3 * m + t * 0.03, 0.85, 0.55 + 0.45 * m)
}
