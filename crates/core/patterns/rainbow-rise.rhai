// name: Rainbow rise
// description: Bands of rainbow colour climbing up the tree.
// fps: 30
// duration: 8

let speed = 0.25;   // colour cycles per second
let bands = 1.5;    // how many rainbows fit in the tree height

fn pixel(led, t) {
    hsv(led.h * bands - t * speed, 1.0, 1.0)
}
