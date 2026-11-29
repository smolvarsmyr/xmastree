// name: Candy cane
// description: Red and white stripes spiral around the tree.
// fps: 30
// duration: 10

let stripes = 3.0;   // red stripes around the tree
let twist = 1.2;     // turns from bottom to top
let speed = 0.25;    // turns per second

fn pixel(led, t) {
    let s = fract((led.a + led.h * twist - t * speed) * stripes);
    if s < 0.5 { rgb(220, 0, 10) } else { WHITE * 0.8 }
}
