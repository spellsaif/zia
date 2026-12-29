// Lightweight lexical highlighting for the curated documentation examples.
// Tokens are rendered as text nodes, never HTML.
(function (root) {
  const keywords = new Set("async await break case catch class const continue debugger default delete do else export extends finally for from function if import in instanceof let new of return static super switch this throw try typeof var void while with yield as satisfies interface type enum implements public private protected readonly declare abstract keyof infer namespace".split(" "));
  const types = new Set("string number boolean bigint symbol unknown never any object undefined null".split(" "));
  const builtins = new Set("Zia console Response Request Headers URL URLSearchParams TextEncoder TextDecoder Promise Array Object Map Set Date Math JSON Error Uint8Array fetch setTimeout clearTimeout setInterval clearInterval queueMicrotask".split(" "));
  const pattern = /(?<comment>\/\/[^\r\n]*|\/\*[\s\S]*?\*\/)|(?<string>"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'|`(?:\\[\s\S]|[^`\\])*`)|(?<number>\b(?:0[xX][\da-fA-F]+|0[bB][01]+|0[oO][0-7]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)(?:n)?\b)|(?<word>[A-Za-z_$][\w$]*)|(?<operator>=>|===|!==|==|!=|\?\.|\?\?|\*\*|&&|\|\||[=+\-*/%!?<>:&|^~])|(?<punctuation>[{}()[\],.;])/g;
  function tokenize(source, language) {
    const tokens=[];let cursor=0;
    for (const m of source.matchAll(pattern)) {
      if (m.index>cursor) tokens.push({text:source.slice(cursor,m.index),kind:""});
      let kind=Object.keys(m.groups).find(k=>m.groups[k]!==undefined);
      const after=source.slice(m.index+m[0].length);
      if(kind==="word") {
        if(m[0]==="true"||m[0]==="false"||m[0]==="null"||m[0]==="undefined")kind="literal";
        else if(keywords.has(m[0]))kind="keyword";
        else if(language==="ts"&&types.has(m[0]))kind="type";
        else if(builtins.has(m[0]))kind="builtin";
        else if(/^\s*\(/.test(after))kind="function";
        else kind="";
      }else if(kind==="string"&&language==="json"&&/^\s*:/.test(after))kind="property";
      tokens.push({text:m[0],kind});cursor=m.index+m[0].length;
    }
    if(cursor<source.length)tokens.push({text:source.slice(cursor),kind:""});
    return tokens;
  }
  function highlight(code,language) {
    if(!["js","ts","json"].includes(language))return;
    const doc=code.ownerDocument,fragment=doc.createDocumentFragment();
    for(const token of tokenize(code.textContent,language)){
      if(!token.kind)fragment.append(doc.createTextNode(token.text));
      else{const span=doc.createElement("span");span.className="syntax-"+token.kind;span.textContent=token.text;fragment.append(span);}
    }
    code.replaceChildren(fragment);
  }
  root.ZiaSyntax={tokenize,highlight};
})(typeof window!=="undefined"?window:module.exports);
