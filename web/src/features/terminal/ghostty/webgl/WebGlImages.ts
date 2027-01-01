import {
  type InlineBitmap,
  type InlineImage,
  NO_IMAGES,
} from "@tyller/ghostty-core/protocol";
import { type ImageGrid, imageQuad } from "../gpu/imageGeometry";
import { createProgram, requiredUniform } from "./webGlShaders";

const VERTEX = `#version 300 es
uniform vec4 dest;
uniform vec4 crop;
out vec2 uv;
void main() {
  vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1);
  uv = crop.xy + q * crop.zw;
  vec2 p = dest.xy + q * dest.zw;
  gl_Position = vec4(p * vec2(2.,-2.) + vec2(-1.,1.),0.,1.);
}`;
const FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D pixels;
in vec2 uv;
out vec4 color;
void main() { color = texture(pixels,uv); }`;

export class WebGlImages {
  private images = NO_IMAGES;
  private readonly textures = new Map<InlineBitmap, WebGLTexture>();
  private program: WebGLProgram | null = null;

  constructor(private readonly gl: WebGL2RenderingContext) {}

  update(images: readonly InlineImage[]): boolean {
    if (images === this.images) return false;
    this.clear();
    this.images = images;
    if (!images.length) return true;
    const gl = this.gl;
    this.program ??= createProgram(gl, VERTEX, FRAGMENT);
    gl.activeTexture(gl.TEXTURE0);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    const max = gl.getParameter(gl.MAX_TEXTURE_SIZE);
    for (const { bitmap } of images) {
      if (
        this.textures.has(bitmap) ||
        bitmap.width > max ||
        bitmap.height > max
      )
        continue;
      const texture = gl.createTexture();
      if (!texture) continue;
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        bitmap.width,
        bitmap.height,
        0,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        bitmap.rgba,
      );
      this.textures.set(bitmap, texture);
    }
    return true;
  }

  draw(grid: ImageGrid, front: boolean) {
    if (!this.program || !this.images.length) return;
    const gl = this.gl;
    gl.useProgram(this.program);
    gl.bindVertexArray(null);
    gl.activeTexture(gl.TEXTURE0);
    const dest = requiredUniform(gl, this.program, "dest");
    const crop = requiredUniform(gl, this.program, "crop");
    for (const image of this.images) {
      if (image.z >= 0 !== front) continue;
      const texture = this.textures.get(image.bitmap);
      if (!texture) continue;
      const quad = imageQuad(image, grid);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.uniform4fv(dest, quad, 0, 4);
      gl.uniform4fv(crop, quad, 4, 4);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
  }

  clear() {
    this.images = NO_IMAGES;
    for (const texture of this.textures.values())
      this.gl.deleteTexture(texture);
    this.textures.clear();
  }

  dispose() {
    this.clear();
    if (this.program) this.gl.deleteProgram(this.program);
    this.program = null;
  }
}
