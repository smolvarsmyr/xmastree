// name: Rainbow ripple
// description: Rings of colour expand outwards from the middle of the tree.
// fps: 30
// duration: 10

let centre_z = HEIGHT * 0.45;

fn pixel(led, t) {
    let d = led.dist(0.0, 0.0, centre_z);
    let v = wave(d * 1.2 - t * 0.8);
    hsv(d * 0.3 - t * 0.1, 1.0, v * v)
}
