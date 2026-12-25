import { GLYPH_FLOATS, RECTANGLE_FLOATS } from "./webGlRendererModel";

export const PROJECTION_MATRIX = new Float32Array([
  2, 0, 0, 0, 0, -2, 0, 0, 0, 0, 1, 0, -1, 1, 0, 1,
]);

export type Program = {
  readonly value: WebGLProgram;
  readonly projection: WebGLUniformLocation;
};

export type GlyphProgram = Program & {
  readonly resolution: WebGLUniformLocation;
  readonly atlas: WebGLUniformLocation;
  readonly colorAtlas: WebGLUniformLocation;
  readonly textBlinkVisible: WebGLUniformLocation;
  readonly cursor: WebGLUniformLocation;
  readonly cursorText: WebGLUniformLocation;
  readonly cursorBox: WebGLUniformLocation;
  readonly cells: WebGLUniformLocation;
  readonly contrast: WebGLUniformLocation;
  readonly gamma: WebGLUniformLocation;
};

export type RendererResources = {
  readonly colorProgram: Program;
  readonly glyphProgram: GlyphProgram;
  readonly backgroundVao: WebGLVertexArrayObject;
  readonly cursorVao: WebGLVertexArrayObject;
  readonly glyphVao: WebGLVertexArrayObject;
  readonly backgroundBuffer: WebGLBuffer;
  readonly cursorBuffer: WebGLBuffer;
  readonly glyphBuffer: WebGLBuffer;
  readonly buffers: readonly WebGLBuffer[];
  readonly vaos: readonly WebGLVertexArrayObject[];
  readonly programs: readonly WebGLProgram[];
};

export function createRendererResources(gl: WebGL2RenderingContext): RendererResources {
    const colorProgramValue = createProgram(
      gl,
      COLOR_VERTEX_SHADER,
      COLOR_FRAGMENT_SHADER,
    );
    const glyphProgramValue = createProgram(
      gl,
      GLYPH_VERTEX_SHADER,
      GLYPH_FRAGMENT_SHADER,
    );
    const colorProjection = requiredUniform(
      gl,
      colorProgramValue,
      "u_projection",
    );
    const glyphProjection = requiredUniform(
      gl,
      glyphProgramValue,
      "u_projection",
    );
    const glyphResolution = requiredUniform(
      gl,
      glyphProgramValue,
      "u_resolution",
    );
    const glyphAtlas = requiredUniform(gl, glyphProgramValue, "u_atlas");
    const glyphColorAtlas = requiredUniform(
      gl,
      glyphProgramValue,
      "u_color_atlas",
    );
    const glyphTextBlinkVisible = requiredUniform(
      gl,
      glyphProgramValue,
      "u_text_blink_visible",
    );
    const glyphCursor = requiredUniform(gl, glyphProgramValue, "u_cursor");
    const glyphCursorText = requiredUniform(
      gl,
      glyphProgramValue,
      "u_cursor_text",
    );
    const glyphCursorBox = requiredUniform(
      gl,
      glyphProgramValue,
      "u_cursor_box",
    );
    const glyphCells = requiredUniform(gl, glyphProgramValue, "u_cells");
    const glyphContrast = requiredUniform(gl, glyphProgramValue, "u_contrast");
    const glyphGamma = requiredUniform(gl, glyphProgramValue, "u_gamma");

    const backgroundBuffer = requiredBuffer(gl);
    const cursorBuffer = requiredBuffer(gl);
    const glyphBuffer = requiredBuffer(gl);
    const unitQuadBuffer = requiredBuffer(gl);
    gl.bindBuffer(gl.ARRAY_BUFFER, unitQuadBuffer);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]),
      gl.STATIC_DRAW,
    );
    const elementBuffer = requiredBuffer(gl);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, elementBuffer);
    gl.bufferData(
      gl.ELEMENT_ARRAY_BUFFER,
      new Uint8Array([0, 1, 2, 3]),
      gl.STATIC_DRAW,
    );
    const backgroundVao = createRectangleVao(
      gl,
      backgroundBuffer,
      unitQuadBuffer,
      elementBuffer,
    );
    const cursorVao = createRectangleVao(
      gl,
      cursorBuffer,
      unitQuadBuffer,
      elementBuffer,
    );
    const glyphVao = createGlyphVao(
      gl,
      glyphBuffer,
      unitQuadBuffer,
      elementBuffer,
    );

    return {
      colorProgram: {
        value: colorProgramValue,
        projection: colorProjection,
      },
      glyphProgram: {
        value: glyphProgramValue,
        projection: glyphProjection,
        resolution: glyphResolution,
        atlas: glyphAtlas,
        colorAtlas: glyphColorAtlas,
        textBlinkVisible: glyphTextBlinkVisible,
        cursor: glyphCursor,
        cursorText: glyphCursorText,
        cursorBox: glyphCursorBox,
        cells: glyphCells,
        contrast: glyphContrast,
        gamma: glyphGamma,
      },
      backgroundVao,
      cursorVao,
      glyphVao,
      backgroundBuffer,
      cursorBuffer,
      glyphBuffer,
      buffers: [
        backgroundBuffer,
        cursorBuffer,
        glyphBuffer,
        unitQuadBuffer,
        elementBuffer,
      ],
      vaos: [backgroundVao, cursorVao, glyphVao],
      programs: [colorProgramValue, glyphProgramValue],
    };

}

function createRectangleVao(
  gl: WebGL2RenderingContext,
  attributesBuffer: WebGLBuffer,
  unitQuadBuffer: WebGLBuffer,
  elementBuffer: WebGLBuffer,
): WebGLVertexArrayObject {
  const vao = requiredVertexArray(gl);
  gl.bindVertexArray(vao);
  bindUnitQuad(gl, unitQuadBuffer, elementBuffer, 4);
  gl.bindBuffer(gl.ARRAY_BUFFER, attributesBuffer);
  configureAttribute(gl, 0, 2, RECTANGLE_FLOATS, 0);
  configureAttribute(gl, 1, 2, RECTANGLE_FLOATS, 2);
  configureAttribute(gl, 2, 4, RECTANGLE_FLOATS, 4);
  configureAttribute(gl, 3, 1, RECTANGLE_FLOATS, 8);
  return vao;
}

function createGlyphVao(
  gl: WebGL2RenderingContext,
  attributesBuffer: WebGLBuffer,
  unitQuadBuffer: WebGLBuffer,
  elementBuffer: WebGLBuffer,
): WebGLVertexArrayObject {
  const vao = requiredVertexArray(gl);
  gl.bindVertexArray(vao);
  bindUnitQuad(gl, unitQuadBuffer, elementBuffer, 0);
  gl.bindBuffer(gl.ARRAY_BUFFER, attributesBuffer);
  configureAttribute(gl, 1, 2, GLYPH_FLOATS, 0);
  configureAttribute(gl, 2, 2, GLYPH_FLOATS, 2);
  configureAttribute(gl, 3, 2, GLYPH_FLOATS, 4);
  configureAttribute(gl, 4, 2, GLYPH_FLOATS, 6);
  configureAttribute(gl, 5, 4, GLYPH_FLOATS, 8);
  configureAttribute(gl, 6, 1, GLYPH_FLOATS, 12);
  configureAttribute(gl, 7, 2, GLYPH_FLOATS, 13);
  return vao;
}

function bindUnitQuad(
  gl: WebGL2RenderingContext,
  vertices: WebGLBuffer,
  indices: WebGLBuffer,
  location: number,
): void {
  gl.bindBuffer(gl.ARRAY_BUFFER, vertices);
  gl.enableVertexAttribArray(location);
  gl.vertexAttribPointer(location, 2, gl.FLOAT, false, 0, 0);
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, indices);
}

function configureAttribute(
  gl: WebGL2RenderingContext,
  location: number,
  size: number,
  stride: number,
  offset: number,
): void {
  gl.enableVertexAttribArray(location);
  gl.vertexAttribPointer(
    location,
    size,
    gl.FLOAT,
    false,
    stride * Float32Array.BYTES_PER_ELEMENT,
    offset * Float32Array.BYTES_PER_ELEMENT,
  );
  gl.vertexAttribDivisor(location, 1);
}

function createProgram(
  gl: WebGL2RenderingContext,
  vertexSource: string,
  fragmentSource: string,
): WebGLProgram {
  const program = gl.createProgram();
  if (!program) throw new Error("Failed to allocate a WebGL program");
  const vertex = createShader(gl, gl.VERTEX_SHADER, vertexSource);
  const fragment = createShader(gl, gl.FRAGMENT_SHADER, fragmentSource);
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const detail = gl.getProgramInfoLog(program) || "unknown link error";
    gl.deleteProgram(program);
    throw new Error(`Failed to link the WebGL terminal program: ${detail}`);
  }
  return program;
}

function createShader(
  gl: WebGL2RenderingContext,
  kind: number,
  source: string,
): WebGLShader {
  const shader = gl.createShader(kind);
  if (!shader) throw new Error("Failed to allocate a WebGL shader");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const detail = gl.getShaderInfoLog(shader) || "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`Failed to compile a WebGL terminal shader: ${detail}`);
  }
  return shader;
}

function requiredUniform(
  gl: WebGL2RenderingContext,
  program: WebGLProgram,
  name: string,
): WebGLUniformLocation {
  const location = gl.getUniformLocation(program, name);
  if (!location) throw new Error(`Missing WebGL uniform ${name}`);
  return location;
}

function requiredBuffer(gl: WebGL2RenderingContext): WebGLBuffer {
  const buffer = gl.createBuffer();
  if (!buffer) throw new Error("Failed to allocate a WebGL buffer");
  return buffer;
}

function requiredVertexArray(
  gl: WebGL2RenderingContext,
): WebGLVertexArrayObject {
  const vao = gl.createVertexArray();
  if (!vao) throw new Error("Failed to allocate a WebGL vertex array");
  return vao;
}

export const COLOR_VERTEX_SHADER = `#version 300 es
layout(location = 0) in vec2 a_position;
layout(location = 1) in vec2 a_size;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_decoration;
layout(location = 4) in vec2 a_unitquad;
uniform mat4 u_projection;
out vec4 v_color;
out vec2 v_unitquad;
flat out float v_decoration;
void main() {
  vec2 zeroToOne = a_position + a_unitquad * a_size;
  gl_Position = u_projection * vec4(zeroToOne, 0.0, 1.0);
  v_color = a_color;
  v_unitquad = a_unitquad;
  v_decoration = a_decoration;
}`;

export const COLOR_FRAGMENT_SHADER = `#version 300 es
precision highp float;
in vec4 v_color;
in vec2 v_unitquad;
flat in float v_decoration;
out vec4 outColor;
void main() {
  int style = int(v_decoration + 0.5);
  if (style == 2 && v_unitquad.y > 0.28 && v_unitquad.y < 0.72) discard;
  if (style == 3) {
    float wave = 0.5 + sin(v_unitquad.x * 12.5663706) * 0.27;
    if (abs(v_unitquad.y - wave) > 0.18) discard;
  }
  if (style == 4 && fract(v_unitquad.x * 4.0) > 0.42) discard;
  if (style == 5 && fract(v_unitquad.x * 2.0) > 0.68) discard;
  outColor = v_color;
}`;

export const GLYPH_VERTEX_SHADER = `#version 300 es
layout(location = 0) in vec2 a_unitquad;
layout(location = 1) in vec2 a_offset;
layout(location = 2) in vec2 a_size;
layout(location = 3) in vec2 a_texcoord;
layout(location = 4) in vec2 a_texsize;
layout(location = 5) in vec4 a_color;
layout(location = 6) in float a_intrinsic_color;
layout(location = 7) in vec2 a_cellpos;
uniform mat4 u_projection;
uniform vec2 u_resolution;
uniform vec4 u_cursor;
uniform vec2 u_cells;
out vec2 v_texcoord;
out vec4 v_color;
flat out float v_intrinsic_color;
flat out float v_cursor_on;
void main() {
  vec2 zeroToOne = (a_offset / u_resolution) + a_cellpos + a_unitquad * a_size;
  gl_Position = u_projection * vec4(zeroToOne, 0.0, 1.0);
  v_texcoord = a_texcoord + a_unitquad * a_texsize;
  v_color = a_color;
  vec2 cell = floor(a_cellpos * u_cells + 0.5);
  v_cursor_on = 0.0;
  if (u_cursor.w > 0.5 && cell.y == u_cursor.y && cell.x >= u_cursor.x &&
      cell.x < u_cursor.x + u_cursor.z) {
    v_cursor_on = 1.0;
  }
  v_intrinsic_color = a_intrinsic_color;
}`;

export const GLYPH_FRAGMENT_SHADER = `#version 300 es
precision highp float;
precision highp sampler2D;
uniform sampler2D u_atlas;
uniform sampler2D u_color_atlas;
uniform bool u_text_blink_visible;
uniform vec2 u_contrast;
uniform vec4 u_gamma;
uniform vec2 u_resolution;
uniform vec4 u_cursor_box;
uniform vec3 u_cursor_text;
in vec2 v_texcoord;
in vec4 v_color;
flat in float v_intrinsic_color;
flat in float v_cursor_on;
out vec4 outColor;
float applyContrast(float coverage, vec3 foreground) {
  float lightness = dot(foreground, vec3(0.30, 0.59, 0.11));
  float k = u_contrast.x * clamp(4.0 * (0.75 - lightness), 0.0, 1.0);
  float enhanced = coverage * (k + 1.0) / (coverage * k + 1.0);
  float intensity = dot(foreground, vec3(0.25, 0.5, 0.25));
  float corrected = enhanced + enhanced * (1.0 - enhanced) *
    ((u_gamma.x * intensity + u_gamma.y) * enhanced + (u_gamma.z * intensity + u_gamma.w));
  return clamp(mix(enhanced, corrected, u_contrast.y), 0.0, 1.0);
}
void main() {
  vec3 rgb = v_color.rgb;
  float alpha = abs(v_color.a);
  if (v_cursor_on > 0.5) {
    vec2 at = vec2(gl_FragCoord.x, u_resolution.y - gl_FragCoord.y);
    if (at.x >= u_cursor_box.x && at.y >= u_cursor_box.y && at.x < u_cursor_box.z && at.y < u_cursor_box.w) {
      rgb = u_cursor_text;
      alpha = 1.0;
    }
  }
  if (v_color.a < 0.0 && !u_text_blink_visible) alpha = 0.0;
  if (v_intrinsic_color > 0.5 && v_intrinsic_color < 1.5) {
    vec4 color = texture(u_color_atlas, v_texcoord);
    outColor = vec4(color.rgb, alpha * color.a);
  } else {
    float coverage = texture(u_atlas, v_texcoord).r;
    if (v_intrinsic_color < 1.5 && (u_contrast.x > 0.0 || u_contrast.y > 0.0)) {
      coverage = applyContrast(coverage, rgb);
    }
    outColor = vec4(rgb, alpha * coverage);
  }
}`;
