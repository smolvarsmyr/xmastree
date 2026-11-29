// name: String chase
// description: A comet runs along the string in wiring order. Handy for checking LED numbering.
// fps: 30
// duration: 15

let tail = 15.0;
let speed = 40.0;   // LEDs per second

fn pixel(led, t) {
    let head = (t * speed) % N;
    let d = head - led.i;
    if d >= 0.0 && d < tail { hsv(led.f, 1.0, 1.0 - d / tail) } else { BLACK }
}
