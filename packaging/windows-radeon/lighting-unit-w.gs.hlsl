// Rectangle-list completion for the position-only lighting pipeline. Its
// translated vertex shader writes W = 1 at its only position export.
// The host checks both active shaders before linking this geometry stage.
struct Vertex {
    float4 position : SV_Position;
};

[maxvertexcount(6)]
void main(triangle Vertex input[3], inout TriangleStream<Vertex> stream) {
    float3 a = input[0].position.xyz;
    float3 b = input[1].position.xyz;
    float3 c = input[2].position.xyz;

    bool2 ab = a.xy == b.xy;
    bool2 ac = a.xy == c.xy;
    bool2 bc = b.xy == c.xy;
    bool distinct = !(all(ab) || all(ac) || all(bc));
    bool cornerA = distinct && ((ab.x && ac.y) || (ac.x && ab.y));
    bool cornerB = distinct && !cornerA && ((bc.x && ab.y) || (ab.x && bc.y));
    bool cornerC = distinct && !cornerA && !cornerB && ((ac.x && bc.y) || (bc.x && ac.y));

    // Keep the addition and subtraction in the generic GS's order. For
    // three non-rectangle vertices that stage repeats A as the fourth.
    float3 side1 = cornerA ? b : (cornerB ? c : a);
    float3 side2 = cornerA ? c : (cornerB ? a : b);
    float3 corner = cornerA ? a : (cornerB ? b : c);
    precise float3 opposite = (side1 + side2) - corner;
    float3 fourth = (cornerA || cornerB || cornerC) ? opposite : a;

    // Both triangles start at A, including the fallback's degenerate second
    // triangle. Preserve winding, diagonal, provoking vertex and strip cut.
    Vertex outVertex;
    outVertex.position = float4(a, 1);
    stream.Append(outVertex);
    outVertex.position = float4(b, 1);
    stream.Append(outVertex);
    outVertex.position = float4(cornerA ? fourth : c, 1);
    stream.Append(outVertex);
    stream.RestartStrip();
    outVertex.position = float4(a, 1);
    stream.Append(outVertex);
    outVertex.position = float4(cornerB ? c : fourth, 1);
    stream.Append(outVertex);
    outVertex.position = float4(cornerB ? fourth : (cornerA ? c : b), 1);
    stream.Append(outVertex);
}
