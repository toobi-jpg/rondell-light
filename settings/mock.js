/* Settings page (its scripts share one scope: see base.js): the mock host that plays Rondell in a plain browser. Not in the exe:
   base.js loads it only when there is no window.ipc. */
'use strict';

// Provider logos as in src/icons.rs: @lobehub/icons-static-svg 1.95.1 (MIT); the marks are their owners' trademarks
const MOCK_ICONS = {
  claude: { path: 'M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z', color: '#D97757' },
  gemini: { path: 'M20.616 10.835a14.147 14.147 0 01-4.45-3.001 14.111 14.111 0 01-3.678-6.452.503.503 0 00-.975 0 14.134 14.134 0 01-3.679 6.452 14.155 14.155 0 01-4.45 3.001c-.65.28-1.318.505-2.002.678a.502.502 0 000 .975c.684.172 1.35.397 2.002.677a14.147 14.147 0 014.45 3.001 14.112 14.112 0 013.679 6.453.502.502 0 00.975 0c.172-.685.397-1.351.677-2.003a14.145 14.145 0 013.001-4.45 14.113 14.113 0 016.453-3.678.503.503 0 000-.975 13.245 13.245 0 01-2.003-.678z', color: '#3186FF' },
  openai: { path: 'M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z', color: '#FFFFFF' },
  // the compatible providers' (icons.rs)
  deepseek: { path: 'M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614zm1-6.44a.306.306 0 01.415-.287.302.302 0 01.2.288.306.306 0 01-.31.307.303.303 0 01-.304-.308zm3.11 1.596c-.2.081-.399.151-.59.16a1.245 1.245 0 01-.798-.254c-.274-.23-.47-.358-.552-.758a1.73 1.73 0 01.016-.588c.07-.327-.008-.537-.239-.727-.187-.156-.426-.199-.688-.199a.559.559 0 01-.254-.078c-.11-.054-.2-.19-.114-.358.028-.054.16-.186.192-.21.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.391.451.462.576.685.914.176.265.336.537.445.848.067.195-.019.354-.25.452z', color: '#4D6BFE' },
  mistral: { path: 'M3.428 3.4h3.429v3.428h3.429v3.429h-.002 3.431V6.828h3.427V3.4h3.43v13.714H24v3.429H13.714v-3.428h-3.428v-3.429h-3.43v3.428h3.43v3.429H0v-3.429h3.428V3.4zm10.286 13.715h3.428v-3.429h-3.427v3.429z', color: '#FA500F' },
  xai: { path: 'M6.469 8.776L16.512 23h-4.464L2.005 8.776H6.47zm-.004 7.9l2.233 3.164L6.467 23H2l4.465-6.324zM22 2.582V23h-3.659V7.764L22 2.582zM22 1l-9.952 14.095-2.233-3.163L17.533 1H22z', color: '#FFFFFF' },
  groq: { path: 'M12.036 2c-3.853-.035-7 3-7.036 6.781-.035 3.782 3.055 6.872 6.908 6.907h2.42v-2.566h-2.292c-2.407.028-4.38-1.866-4.408-4.23-.029-2.362 1.901-4.298 4.308-4.326h.1c2.407 0 4.358 1.915 4.365 4.278v6.305c0 2.342-1.944 4.25-4.323 4.279a4.375 4.375 0 01-3.033-1.252l-1.851 1.818A7 7 0 0012.029 22h.092c3.803-.056 6.858-3.083 6.879-6.816v-6.5C18.907 4.963 15.817 2 12.036 2z', color: '#F55036' },
  moonshot: { path: 'M1.052 16.916l9.539 2.552a21.007 21.007 0 00.06 2.033l5.956 1.593a11.997 11.997 0 01-5.586.865l-.18-.016-.044-.004-.084-.009-.094-.01a11.605 11.605 0 01-.157-.02l-.107-.014-.11-.016a11.962 11.962 0 01-.32-.051l-.042-.008-.075-.013-.107-.02-.07-.015-.093-.019-.075-.016-.095-.02-.097-.023-.094-.022-.068-.017-.088-.022-.09-.024-.095-.025-.082-.023-.109-.03-.062-.02-.084-.025-.093-.028-.105-.034-.058-.019-.08-.026-.09-.031-.066-.024a6.293 6.293 0 01-.044-.015l-.068-.025-.101-.037-.057-.022-.08-.03-.087-.035-.088-.035-.079-.032-.095-.04-.063-.028-.063-.027a5.655 5.655 0 01-.041-.018l-.066-.03-.103-.047-.052-.024-.096-.046-.062-.03-.084-.04-.086-.044-.093-.047-.052-.027-.103-.055-.057-.03-.058-.032a6.49 6.49 0 01-.046-.026l-.094-.053-.06-.034-.051-.03-.072-.041-.082-.05-.093-.056-.052-.032-.084-.053-.061-.039-.079-.05-.07-.047-.053-.035a7.785 7.785 0 01-.054-.036l-.044-.03-.044-.03a6.066 6.066 0 01-.04-.028l-.057-.04-.076-.054-.069-.05-.074-.054-.056-.042-.076-.057-.076-.059-.086-.067-.045-.035-.064-.052-.074-.06-.089-.073-.046-.039-.046-.039a7.516 7.516 0 01-.043-.037l-.045-.04-.061-.053-.07-.062-.068-.06-.062-.058-.067-.062-.053-.05-.088-.084a13.28 13.28 0 01-.099-.097l-.029-.028-.041-.042-.069-.07-.05-.051-.05-.053a6.457 6.457 0 01-.168-.179l-.08-.088-.062-.07-.071-.08-.042-.049-.053-.062-.058-.068-.046-.056a7.175 7.175 0 01-.027-.033l-.045-.055-.066-.082-.041-.052-.05-.064-.02-.025a11.99 11.99 0 01-1.44-2.402zm-1.02-5.794l11.353 3.037a20.468 20.468 0 00-.469 2.011l10.817 2.894a12.076 12.076 0 01-1.845 2.005L.657 15.923l-.016-.046-.035-.104a11.965 11.965 0 01-.05-.153l-.007-.023a11.896 11.896 0 01-.207-.741l-.03-.126-.018-.08-.021-.097-.018-.081-.018-.09-.017-.084-.018-.094c-.026-.141-.05-.283-.071-.426l-.017-.118-.011-.083-.013-.102a12.01 12.01 0 01-.019-.161l-.005-.047a12.12 12.12 0 01-.034-2.145zm1.593-5.15l11.948 3.196c-.368.605-.705 1.231-1.01 1.875l11.295 3.022c-.142.82-.368 1.612-.668 2.365l-11.55-3.09L.124 10.26l.015-.1.008-.049.01-.067.015-.087.018-.098c.026-.148.056-.295.088-.442l.028-.124.02-.085.024-.097c.022-.09.045-.18.07-.268l.028-.102.023-.083.03-.1.025-.082.03-.096.026-.082.031-.095a11.896 11.896 0 011.01-2.232zm4.442-4.4L17.352 4.59a20.77 20.77 0 00-1.688 1.721l7.823 2.093c.267.852.442 1.744.513 2.665L2.106 5.213l.045-.065.027-.04.04-.055.046-.065.055-.076.054-.072.064-.086.05-.065.057-.073.055-.07.06-.074.055-.069.065-.077.054-.066.066-.077.053-.06.072-.082.053-.06.067-.074.054-.058.073-.078.058-.06.063-.067.168-.17.1-.098.059-.056.076-.071a12.084 12.084 0 012.272-1.677zM12.017 0h.097l.082.001.069.001.054.002.068.002.046.001.076.003.047.002.06.003.054.002.087.005.105.007.144.011.088.007.044.004.077.008.082.008.047.005.102.012.05.006.108.014.081.01.042.006.065.01.207.032.07.012.065.011.14.026.092.018.11.022.046.01.075.016.041.01L14.7.3l.042.01.065.015.049.012.071.017.096.024.112.03.113.03.113.032.05.015.07.02.078.024.073.023.05.016.05.016.076.025.099.033.102.036.048.017.064.023.093.034.11.041.116.045.1.04.047.02.06.024.041.018.063.026.04.018.057.025.11.048.1.046.074.035.075.036.06.028.092.046.091.045.102.052.053.028.049.026.046.024.06.033.041.022.052.029.088.05.106.06.087.051.057.034.053.032.096.059.088.055.098.062.036.024.064.041.084.056.04.027.062.042.062.043.023.017c.054.037.108.075.161.114l.083.06.065.048.056.043.086.065.082.064.04.03.05.041.086.069.079.065.085.071c.712.6 1.353 1.283 1.909 2.031L7.222.994l.062-.027.065-.028.081-.034.086-.035c.113-.045.227-.09.341-.131l.096-.035.093-.033.084-.03.096-.031c.087-.03.176-.058.264-.085l.091-.027.086-.025.102-.03.085-.023.1-.026L9.04.37l.09-.023.091-.022.095-.022.09-.02.098-.021.091-.02.095-.018.092-.018.1-.018.091-.016.098-.017.092-.014.097-.015.092-.013.102-.013.091-.012.105-.012.09-.01.105-.01c.093-.01.186-.018.28-.024l.106-.008.09-.005.11-.006.093-.004.1-.004.097-.002.099-.002.197-.002z', color: '#FFFFFF' },
  minimax: { path: 'M16.278 2c1.156 0 2.093.927 2.093 2.07v12.501a.74.74 0 00.744.709.74.74 0 00.743-.709V9.099a2.06 2.06 0 012.071-2.049A2.06 2.06 0 0124 9.1v6.561a.649.649 0 01-.652.645.649.649 0 01-.653-.645V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v7.472a2.037 2.037 0 01-2.048 2.026 2.037 2.037 0 01-2.048-2.026v-12.5a.785.785 0 00-.788-.753.785.785 0 00-.789.752l-.001 15.904A2.037 2.037 0 0113.441 22a2.037 2.037 0 01-2.048-2.026V18.04c0-.356.292-.645.652-.645.36 0 .652.289.652.645v1.934c0 .263.142.506.372.638.23.131.514.131.744 0a.734.734 0 00.372-.638V4.07c0-1.143.937-2.07 2.093-2.07zm-5.674 0c1.156 0 2.093.927 2.093 2.07v11.523a.648.648 0 01-.652.645.648.648 0 01-.652-.645V4.07a.785.785 0 00-.789-.78.785.785 0 00-.789.78v14.013a2.06 2.06 0 01-2.07 2.048 2.06 2.06 0 01-2.071-2.048V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v3.8a2.06 2.06 0 01-2.071 2.049A2.06 2.06 0 010 12.9v-1.378c0-.357.292-.646.652-.646.36 0 .653.29.653.646V12.9c0 .418.343.757.766.757s.766-.339.766-.757V9.099a2.06 2.06 0 012.07-2.048 2.06 2.06 0 012.071 2.048v8.984c0 .419.343.758.767.758.423 0 .766-.339.766-.758V4.07c0-1.143.937-2.07 2.093-2.07z', color: '#F03B5D' },
  zai: { path: 'M12.105 2L9.927 4.953H.653L2.83 2h9.276zM23.254 19.048L21.078 22h-9.242l2.174-2.952h9.244zM24 2L9.264 22H0L14.736 2H24z', color: '#FFFFFF' },
  together: { path: 'M23.197 4.503A6 6 0 0015 2.307a5.973 5.973 0 00-2.995 4.933l5.996.008v.515h-5.996c.039.937.298 1.87.8 2.74a6 6 0 1010.39-6zM.805 4.5A6 6 0 003 12.697a5.972 5.972 0 005.77.127L5.779 7.627l.446-.257 2.997 5.192A6 6 0 10.804 4.5zM12 23.894a6 6 0 005.999-6c0-2.13-1.1-3.996-2.775-5.06l-3.005 5.189-.444-.258 2.997-5.192A6 6 0 1012 23.894z', color: '#0F6FFF' },
  fireworks: { path: 'M14.8 5l-2.801 6.795L9.195 5H7.397l3.072 7.428a1.64 1.64 0 003.038.002L16.598 5H14.8zm1.196 10.352l5.124-5.244-.699-1.669-5.596 5.739a1.664 1.664 0 00-.343 1.807 1.642 1.642 0 001.516 1.012L16 17l8-.02-.699-1.669-7.303.041h-.002zM2.88 10.104l.699-1.669 5.596 5.739c.468.479.603 1.189.343 1.807a1.643 1.643 0 01-1.516 1.012l-8-.018-.002.002.699-1.669 7.303.042-5.122-5.246z', color: '#5019C5' },
  huggingface: { path: 'M16.781 3.277c2.997 1.704 4.844 4.851 4.844 8.258 0 .995-.155 1.955-.443 2.857a1.332 1.332 0 011.125.4 1.41 1.41 0 01.2 1.723c.204.165.352.385.428.632l.017.062c.06.222.12.69-.2 1.166.244.37.279.836.093 1.236-.255.57-.893 1.018-2.128 1.5l-.202.078-.131.048c-.478.173-.89.295-1.061.345l-.086.024c-.89.243-1.808.375-2.732.394-1.32 0-2.3-.36-2.923-1.067a9.852 9.852 0 01-3.18.018C9.778 21.647 8.802 22 7.494 22a11.249 11.249 0 01-2.541-.343l-.221-.06-.273-.08a16.574 16.574 0 01-1.175-.405c-1.237-.483-1.875-.93-2.13-1.501-.186-.4-.151-.867.093-1.236a1.42 1.42 0 01-.2-1.166c.069-.273.226-.516.447-.694a1.41 1.41 0 01.2-1.722c.233-.248.557-.391.917-.407l.078-.001a9.385 9.385 0 01-.44-2.85c0-3.407 1.847-6.554 4.844-8.258a9.822 9.822 0 019.687 0zM4.188 14.758c.125.687 2.357 2.35 2.14 2.707-.19.315-.796-.239-.948-.386l-.041-.04-.168-.147c-.561-.479-2.304-1.9-2.74-1.432-.43.46.119.859 1.055 1.42l.784.467.136.083c1.045.643 1.12.84.95 1.113-.188.295-3.07-2.1-3.34-1.083-.27 1.011 2.942 1.304 2.744 2.006-.2.7-2.265-1.324-2.685-.537-.425.79 2.913 1.718 2.94 1.725l.16.04.175.042c1.227.284 3.565.65 4.435-.604.673-.973.64-1.709-.248-2.61l-.057-.057c-.945-.928-1.495-2.288-1.495-2.288l-.017-.058-.025-.072c-.082-.22-.284-.639-.63-.584-.46.073-.798 1.21.12 1.933l.05.038c.977.721-.195 1.21-.573.534l-.058-.104-.143-.25c-.463-.799-1.282-2.111-1.739-2.397-.532-.332-.907-.148-.782.541zm14.842-.541c-.533.335-1.563 2.074-1.94 2.751a.613.613 0 01-.687.302.436.436 0 01-.176-.098.303.303 0 01-.049-.06l-.014-.028-.008-.02-.007-.019-.003-.013-.003-.017a.289.289 0 01-.004-.048c0-.12.071-.266.25-.427.026-.024.054-.047.084-.07l.047-.036c.022-.016.043-.032.063-.049.883-.71.573-1.81.131-1.917l-.031-.006-.056-.004a.368.368 0 00-.062.006l-.028.005-.042.014-.039.017-.028.015-.028.019-.036.027-.023.02c-.173.158-.273.428-.31.542l-.016.054s-.53 1.309-1.439 2.234l-.054.054c-.365.358-.596.69-.702 1.018-.143.437-.066.868.21 1.353.055.097.117.195.187.296.882 1.275 3.282.876 4.494.59l.286-.07.25-.074c.276-.084.736-.233 1.2-.42l.188-.077.065-.028.064-.028.124-.056.081-.038c.529-.252.964-.543.994-.827l.001-.036a.299.299 0 00-.037-.139c-.094-.176-.271-.212-.491-.168l-.045.01c-.044.01-.09.024-.136.04l-.097.035-.054.022c-.559.23-1.238.705-1.607.745h.006a.452.452 0 01-.05.003h-.024l-.024-.003-.023-.005c-.068-.016-.116-.06-.14-.142a.22.22 0 01-.005-.1c.062-.345.958-.595 1.713-.91l.066-.028c.528-.224.97-.483.985-.832v-.04a.47.47 0 00-.016-.098c-.048-.18-.175-.251-.36-.251-.785 0-2.55 1.36-2.92 1.36-.025 0-.048-.007-.058-.024a.6.6 0 01-.046-.088c-.1-.238.068-.462 1.06-1.066l.209-.126c.538-.32 1.01-.588 1.341-.831.29-.212.475-.406.503-.6l.003-.028c.008-.113-.038-.227-.147-.344a.266.266 0 00-.07-.054l-.034-.015-.013-.005a.403.403 0 00-.13-.02c-.162 0-.369.07-.595.18-.637.313-1.431.952-1.826 1.285l-.249.215-.033.033c-.08.078-.288.27-.493.386l-.071.037-.041.019a.535.535 0 01-.122.036h.005a.346.346 0 01-.031.003l.01-.001-.013.001c-.079.005-.145-.021-.19-.095a.113.113 0 01-.014-.065c.027-.465 2.034-1.991 2.152-2.642l.009-.048c.1-.65-.271-.817-.791-.493zM11.938 2.984c-4.798 0-8.688 3.829-8.688 8.55 0 .692.083 1.364.24 2.008l.008-.009c.252-.298.612-.46 1.017-.46.355.008.699.117.993.312.22.14.465.384.715.694.261-.372.69-.598 1.15-.605.852 0 1.367.728 1.562 1.383l.047.105.06.127c.192.396.595 1.139 1.143 1.68 1.06 1.04 1.324 2.115.8 3.266a8.865 8.865 0 002.024-.014c-.505-1.12-.26-2.17.74-3.186l.066-.066c.695-.684 1.157-1.69 1.252-1.912.195-.655.708-1.383 1.56-1.383.46.007.889.233 1.15.605.25-.31.495-.553.718-.694a1.87 1.87 0 01.99-.312c.357 0 .682.126.925.36.14-.61.215-1.245.215-1.898 0-4.722-3.89-8.55-8.687-8.55zm1.857 8.926l.439-.212c.553-.264.89-.383.89.152 0 1.093-.771 3.208-3.155 3.262h-.184c-2.325-.052-3.116-2.06-3.156-3.175l-.001-.087c0-1.107 1.452.586 3.25.586.716 0 1.379-.272 1.917-.526zm4.017-3.143c.45 0 .813.358.813.8 0 .441-.364.8-.813.8a.806.806 0 01-.812-.8c0-.442.364-.8.812-.8zm-11.624 0c.448 0 .812.358.812.8 0 .441-.364.8-.812.8a.806.806 0 01-.813-.8c0-.442.364-.8.813-.8zm7.79-.841c.32-.384.846-.54 1.33-.394.483.146.83.564.878 1.06.048.495-.212.97-.659 1.203-.322.168-.447-.477-.767-.585l.002-.003c-.287-.098-.772.362-.925.079a1.215 1.215 0 01.14-1.36zm-4.323 0c.322.384.377.92.14 1.36-.152.283-.64-.177-.925-.079l.003.003c-.108.036-.194.134-.273.24l-.118.165c-.11.15-.22.262-.377.18a1.226 1.226 0 01-.658-1.204c.048-.495.395-.913.878-1.059a1.262 1.262 0 011.33.394z', color: '#FFD21E' },
  vercel: { path: 'M12 0l12 20.785H0L12 0z', color: '#FFFFFF' },
  nvidia: { path: 'M10.212 8.976V7.62c.127-.01.256-.017.388-.021 3.596-.117 5.957 3.184 5.957 3.184s-2.548 3.647-5.282 3.647a3.227 3.227 0 01-1.063-.175v-4.109c1.4.174 1.681.812 2.523 2.258l1.873-1.627a4.905 4.905 0 00-3.67-1.846 6.594 6.594 0 00-.729.044m0-4.476v2.025c.13-.01.259-.019.388-.024 5.002-.174 8.261 4.226 8.261 4.226s-3.743 4.69-7.643 4.69c-.338 0-.675-.031-1.007-.092v1.25c.278.038.558.057.838.057 3.629 0 6.253-1.91 8.794-4.169.421.347 2.146 1.193 2.501 1.564-2.416 2.083-8.048 3.763-11.24 3.763-.308 0-.603-.02-.894-.048V19.5H24v-15H10.21zm0 9.756v1.068c-3.356-.616-4.287-4.21-4.287-4.21a7.173 7.173 0 014.287-2.138v1.172h-.005a3.182 3.182 0 00-2.502 1.178s.615 2.276 2.507 2.931m-5.961-3.3c1.436-1.935 3.604-3.148 5.961-3.336V6.523C5.81 6.887 2 10.723 2 10.723s2.158 6.427 8.21 7.015v-1.166C5.77 16 4.25 10.958 4.25 10.958h-.002z', color: '#74B71B' },
  typesafe: { path: 'M11.96 0L16.49 2.89L16.49 7.11L20.22 9.47L20.22 18.67L12.04 24L7.51 21.11L7.51 16.8L3.78 14.4L3.78 5.33ZM11.16 2.4L5.33 6.18L5.33 12.53L7.51 11.16L7.51 7.07L11.24 4.62ZM12.84 2.4L12.8 4.67L14.93 6.04L14.98 3.78ZM12 6L9.73 7.47L11.96 8.98L14.27 7.51ZM9.11 8.93L9.07 11.16L11.24 12.53L11.24 10.36ZM14.93 8.93L12.8 10.31L12.8 14.4L9.07 16.8L9.07 19.2L14.98 15.38ZM16.58 8.93L16.49 15.38L18.67 16.76L18.67 10.31ZM8.27 12.49L6 13.96L8.22 15.47L10.58 14ZM15.69 16.76L9.73 20.67L12.04 22.13L17.96 18.27Z', color: '#FFFFFF' },
};

/* Plays Rondell (settings.rs) in a plain browser. Tests can set window.rondellMock = { settings, defaults,
   loadError, env } before the page loads; #mock=loaderror shows an unreadable settings file. */
const MOCK_ENV = [{ name: 'ANTHROPIC_API_KEY', set: true }, { name: 'GEMINI_API_KEY', set: true }, { name: 'OPENAI_API_KEY', set: false }];
const mockEncrypt = k => 'mock-encrypted:' + btoa(unescape(encodeURIComponent(k)));
const mockDecrypt = v => { try { return /^mock-encrypted:/.test(v || '') ? decodeURIComponent(escape(atob(v.slice(15)))) : ''; } catch (e) { return ''; } };
/* One step of the mock dry run: what Rondell would do, described */
/* The picture a mock Try it takes: a drawn desktop with a sign-in form (the app sends a JPEG thumbnail, 480 px wide at most);
   the button is where MOCK_BOX says Jev found it (fractions of the picture) */
// core::media::outputs: the active sound outputs (rondellMock.audioOutputs: [] for none)
const mockOutputs = () => (window.rondellMock || {}).audioOutputs || [
  { id: '{0.0.0.00000000}.{5b2d-spk}', name: 'Speakers (Realtek(R) Audio)' }, { id: '{0.0.0.00000000}.{c81f-hp}', name: 'ヘッドホン (WH-1000XM5)' }];
const MOCK_BOX ={ top: 0.3148, bottom: 0.3593, left: 0.4229, right: 0.5063, confidence: 0.85 };
const MOCK_ART = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 270"><rect width="480" height="270" fill="#cfd5e3"/>'
  + '<rect width="64" height="270" fill="#b6bfd2"/><rect x="76" y="14" width="260" height="8" rx="4" fill="#fff"/><rect x="170" y="52" width="120" height="100" rx="6" fill="#fff"/>'
  + '<rect x="180" y="64" width="60" height="6" rx="3" fill="#2b2f3a"/><rect x="180" y="78" width="100" height="6" rx="3" fill="#dfe3ec"/><rect x="203" y="85" width="40" height="12" rx="3" fill="#3a6fe0"/>'
  + '<rect x="180" y="118" width="100" height="5" rx="2.5" fill="#dfe3ec"/><rect x="360" y="60" width="96" height="76" rx="6" fill="#e6e9f1"/></svg>');
// size: the captured area's {w, h} (window.rondellMock.shot, 1920×1080 by default); the art is stretched to its shape, so the box stays on the button
const mockThumb = (z = { w: 1920, h: 1080 }) => {
  const w = Math.min(480, z.w);
  return 'data:image/svg+xml,' + encodeURIComponent(MOCK_ART.replace('<svg ', `<svg width="${w}" height="${Math.round(w * z.h / z.w)}" preserveAspectRatio="none" `));
};
// generate::id_route as the modelMakes reply says it (tests/fixtures/generate/gives.json checks it)
function mockMakes(prov, model) {
  const last = String(model || '').toLowerCase().split('/').pop(), s = p => last.startsWith(p);
  const openai = prov === 'openai', google = prov === 'google', outs = idOuts(prov, model);
  const problem = openai && s('sora-') ? 'OpenAI removed Sora from its API' : google && s('veo-') ? 'Google shut down Veo in the Gemini API' : google && s('imagen-') ? 'Google shut down Imagen' : '';
  return { outs, takes: outs[0] === 'picture' || outs[0] === 'video', ...(problem ? { problem } : {}) };
}
const MOCK_MADE = { picture: 'a picture', video: 'a video', audio: 'a sound' };
// Try it: what an ai step would have made, when a text is one reference alone that stands for it (the engine's lone)
function mockWould(t, mem) {
  const s = String(t || '').trim(), r = /^\{(s[1-9]\d*)\.(picture|file|answer)\}$/.exec(s), id = s === '{result}' ? mem.lastMade : r && r[1];
  return (id && (mem.would || {})[id]) || '';
}
// Paste and Copy: that, or one picture reference alone (Held::what: "a picture" whether its step ran or not)
const mockHeld = (t, mem) => mockWould(t, mem) || (/^\{(s[1-9]\d*\.)?picture\}$/.test(String(t || '').trim()) ? 'a picture' : '');
// Convert's like, as the engine's like_size and like_named: the picture's name, '' when nothing would give it
function mockLike(st, mem) {
  const t = String(st.like || '').trim(), r = /^\{(s[1-9]\d*)\.(picture|answer)\}$/.exec(t), steps = mem.steps || [];
  const shots = steps.filter(x => x.type === 'screenshot'), shotName = no => (shots.length > 1 ? `Screenshot ${no}` : 'Screenshot');
  if (!t || t === '{picture}') return mem.shot || mem.dragged ? shotName(steps.slice(0, steps.findIndex(x => x.id === st.id)).filter(x => x.type === 'screenshot').length) : '';
  const id = t === '{result}' ? mem.lastMade : r && r[1], s = id && steps.find(x => x.id === id);
  if (s && s.type === 'screenshot') return r && r[2] === 'picture' && (mem.vals[id] || s.capture === 'region') ? shotName(shots.indexOf(s) + 1) : '';
  return s && (mem.would || {})[id] === 'a picture' ? (s.type === 'ai' ? 'Generated picture' : 'Converted picture') : '';
}
/* One step of the mock dry run, as the engine's: Screenshot, Find on screen and Render element run (here played), the rest say
   what they would do. Each line's out is what the step gave (docs/data-flow.md "Try it's trace": {id, of, fields}). mem: what the run made
   so far (vals: each step's fields by id; last: the old names' values; shot: the latest Screenshot's id), at: this step's path */
function mockTryStep(st, sample, trace, setResult, stop, walk, mem = { vals: {}, last: {} }, at = []) {
  const name = id => modelName(id) || 'the model';
  const gave = (line, fields, of) => {
    mem.vals[st.id] = fields;
    const rk = resultKey(st);   // {result}: the newest text a step gave, as the engine's give
    if (rk && typeof fields[rk] === 'string') { setResult(fields[rk]); mem.last.result = fields[rk]; mem.lastMade = null; }
    trace.push({ ...line, out: { id: st.id, ...(of !== undefined ? { of } : {}), fields } }); };
  switch (st.type) {
    case 'ai': {
      if (isDecide(st)) { mockAsk(st, sample, gave, trace, mem, walk, stop); break; }
      if (!st.model) { trace.push({ step: st.type, text: S.settings.models.length ? 'No model chosen' : 'Add an AI provider in Settings', ok: false }); stop(); break; }   // (engine step_model)
      // a model that makes something is never called, as the engine's generate_step: the steps after it say what they'd do
      const makes = aiMakes(st), outs = makes.outs || [];
      if (makes.problem) { trace.push({ step: st.type, text: makes.problem, ok: false }); stop(); break; }
      if (outs.length) {
        const what = MOCK_MADE[outs[0]] || 'a picture';
        (mem.would = mem.would || {})[st.id] = what;
        mem.lastMade = st.id;
        trace.push({ step: st.type, text: `Would generate ${what} with ${name(st.model)}`, ok: true });
        break;
      }
      // (in the chat panel too: Try it runs it as a writing step and opens no panel)
      const out = sample.replace(/\btheir going\b/i, 'They’re going').replace(/tomorow/, 'tomorrow').replace(/\bi think its\b/, 'I think it’s').replace(/ but not sure$/, ', but I’m not sure.');
      gave({ step: st.type, text: `${name(st.model)} answered: ${out.slice(0, 200)}`, ok: true, ms: 820 }, { answer: out }); break;
    }
    case 'if': {   // its conditions in order: all (the first that fails decides) or any (the first that holds), as engine if_step
      const all = st.match !== 'any', cs = Array.isArray(st.conds) && st.conds.length ? st.conds : [st];
      let hit = all, why = '';
      for (const c of cs) {
        const cn = mockDataN(c, sample, mem), h = typeof cn === 'string' ? cn : mockTest(cn, sample, mem);
        if (typeof h === 'string') { hit = h; break; }
        why = mockBecause(cn, h, sample, mem);
        if (h !== all) { hit = h; break; }
      }
      if (typeof hit === 'string') { trace.push({ step: 'if', text: hit, ok: false }); stop(); break; }
      if (cs.length > 1 && hit === all) why = all ? `all ${cs.length} were true` : `none of the ${cs.length} were true`;
      mockOutcome(st, hit, then => trace.push({ step: 'if', text: `${hit ? 'Yes' : 'No'}, ${why}, ${then}`, ok: true }), mem, walk); break;
    }
    case 'ask': {   // Try it never shows the ring or the bar: it takes the first choice (or Yes) and says so; Type it gives nothing
      if (st.mode === 'type') { const q = mockFill(String(st.question || ''), sample, mem).trim() || 'Type it'; trace.push({ step: 'ask', text: `Would ask “${mockClip(q, 80)}” (Try it doesn't ask)`, ok: true }); break; }
      if (st.mode === 'yesno') { mockOutcome(st, true, then => gave({ step: 'ask', text: `Took Yes, ${then} (Try it doesn't ask)`, ok: true }, { choice: 'Yes' }), mem, walk); break; }
      const opts = askChoices(st).map(o => mockFill(o, sample, mem).trim()).filter(Boolean).slice(0, 10);
      if (!opts.length) { trace.push({ step: 'ask', text: 'Input: no choices', ok: false }); stop(); break; }
      gave({ step: 'ask', text: `Took ${opts[0]}, the first choice (Try it doesn't ask)`, ok: true }, { choice: opts[0] }); break;
    }
    case 'set': {
      const bad = setProblem(st.name), v = mockFill(st.value, sample, mem);
      if (bad) { trace.push({ step: 'set', text: `Set a value: ${bad}`, ok: false }); stop(); break; }
      (mem.names = mem.names || {})[setId(st.name)] = v;
      gave({ step: 'set', text: `Set ${st.name} to: ${v.slice(0, 200)}${st.keep ? " (Try it doesn't keep it)" : ''}`, ok: true }, { value: v }); break;
    }
    case 'transform': {
      const r = mockText(st, mockFill(st.text || '{selection}', sample, mem));
      if (r.error) { trace.push({ step: 'transform', text: r.error, ok: false }); stop(); break; }
      gave({ step: 'transform', text: st.op === 'extract' && !r.text ? 'Found nothing' : `Changed to: ${r.text.slice(0, 200)}`, ok: true }, { text: r.text }); break;
    }
    case 'readfile': {
      const f = String(st.file || '').trim();
      if (!f) { trace.push({ step: 'readfile', text: 'Read a file: no file chosen', ok: false }); stop(); break; }
      gave({ step: 'readfile', text: `Read ${f.split(/[\\/]/).pop()} (${MOCK_FILE.length.toLocaleString('en-US')} characters)`, ok: true }, { text: MOCK_FILE }); break;
    }
    case 'readtext': {   // the mock's screenshot reads as two lines; nothing is attached or copied
      const from = st.picture || '';
      if (from === '' && !mem.shot && mem.dragged) { trace.push({ step: 'readtext', text: 'Would read the region you drag', ok: true }); break; }
      if (from === '' && !mem.shot) { trace.push({ step: 'readtext', text: 'Read text: no Screenshot before it', ok: false }); stop(); break; }
      if (from) { trace.push({ step: 'readtext', text: from === 'copied' ? 'Read text: no picture is copied' : 'Read text: no image is attached', ok: false }); stop(); break; }
      gave({ step: 'readtext', text: `Read ${MOCK_OCR.length} characters`, ok: true }, { text: MOCK_OCR }); break;
    }
    case 'pickcolor': trace.push({ step: 'pickcolor', text: 'Would let you pick a color on the screen', ok: true }); break;   // never the picker
    case 'panel': {   // the mock's panel is closed, and its history has one conversation, "Trip to Rome"
      const d = panelDo(st), words = mockFill(st.words || '{selection}', sample, mem).trim(), shown = mockFill(st.text || '{result}', sample, mem).trim();
      if ((d === 'open:words' && !words) || (d === 'show' && !shown)) { trace.push({ step: 'panel', text: d === 'show' ? 'Chat panel: nothing to show' : 'Chat panel: no words to look for', ok: false }); stop(); break; }
      trace.push({ step: 'panel', ok: true, text: d === 'close' ? 'Would close the chat panel' : d === 'toggle' ? 'Would show the last answer (the panel is closed)' : d === 'open:history' ? 'Would show the answer history'
        : d === 'show' ? `Would show in the panel: ${shown.slice(0, 200)}` : d === 'open:words' ? (/rome|trip/i.test(words) ? 'Would show the conversation “Trip to Rome”' : 'No conversation has those words') : 'Would show the last answer' });
      break;
    }
    case 'system': {   // the PC is in light mode
      const act = st.action || 'awake';
      if (act === 'wireless') {   // radio::dry_line; an unknown radio or command fails, as wireless_step
        const r = SYS_RADIOS.find(x => x[0] === (st.radio ?? 'wifi')), t = { toggle: 'on or off', on: 'on', off: 'off' }[st.turn ?? 'toggle'];
        if (!r || !t) { trace.push({ step: 'system', text: !r ? 'System: unknown radio' : 'System: unknown radio command', ok: false }); stop(); break; }
        trace.push({ step: 'system', text: `Would turn ${r[1]} ${t}`, ok: true }); break;
      }
      if (act === 'theme') {
        const t = st.theme || 'switch', light = t === 'light';
        if (!['switch', 'light', 'dark'].includes(t)) { trace.push({ step: 'system', text: 'System: unknown theme', ok: false }); stop(); break; }
        gave({ step: 'system', text: `Would switch ${st.appsOnly ? 'apps' : 'apps and Windows'} to ${light ? 'light' : 'dark'} mode`, ok: true }, { theme: light ? 'Light' : 'Dark' }); break;
      }
      if (act === 'brightness') {
        const c = st.change || 'to', s = sysScreen(st), n0 = mockNumField(st, 'amount', c === 'to' ? [0, 100] : [-100, 100], c === 'to' ? 70 : 10, sample, mem);   // (checked in Rust's order)
        const no = !['to', 'up', 'down'].includes(c) ? 'System: unknown brightness change' : n0 == null ? `System: no number for ${c === 'to' ? 'Level' : 'Amount'}` : !s ? 'System: unknown screen' : '';
        if (no) { trace.push({ step: 'system', text: no, ok: false }); stop(); break; }
        const n = mockRound(n0);
        const who = s[0] === 'all' ? 'all screens' : s[0] === 'mouse' ? 'the screen under the mouse' : `the ${s[1].toLowerCase()}`;
        // up / down by a negative goes the other way (a dial's {scroll}); 0 only reads
        const d = c === 'up' ? n : -n;
        const text = c === 'to' ? `Would set the brightness of ${who} to ${n}%` : d === 0 ? `Would read the brightness of ${who}` : `Would ${d > 0 ? 'raise' : 'lower'} the brightness of ${who} by ${Math.abs(d)}`;
        if (c === 'to') gave({ step: 'system', text, ok: true }, { brightness: n }); else trace.push({ step: 'system', text, ok: true });
        break;
      }
      const a = st.awake || 'on', what = st.display ? 'the PC and screen' : 'the PC', m0 = a === 'for' ? mockNumField(st, 'minutes', [1, 1440], 30, sample, mem) : 0, m = m0 == null ? null : mockRound(m0);
      const no = act !== 'awake' ? 'System: unknown command' : !['on', 'for', 'off'].includes(a) ? 'System: unknown keep awake' : m == null ? 'System: no number for Minutes' : '';
      if (no) { trace.push({ step: 'system', text: no, ok: false }); stop(); break; }
      gave({ step: 'system', ok: true, text: a === 'off' ? 'Would stop keeping the PC awake' : a === 'for' ? `Would keep ${what} awake for ${m} minute${m === 1 ? '' : 's'}`
        : `Would keep ${what} awake until you turn it off` }, { awake: a === 'off' ? 'No' : 'Yes' }); break;
    }
    case 'window': {   // Outlook's inbox is in front; a named app is open
      const act = st.action || 'focus', app = String(st.app || '').trim(), front = winFront(st);
      const no = !WINDOW_DO.some(([v]) => v === act) ? 'Window: unknown command' : !front && !app ? 'Window: no app chosen' : '';
      if (no) { trace.push({ step: 'window', text: no, ok: false }); stop(); break; }
      const name = front ? 'Outlook' : appName(app.split(/[\\/]/).pop()).replace(/^./, c => c.toUpperCase()), title = front ? 'Inbox - Outlook' : name;
      // Keep on top switches it on (nothing is on top); Next window: Outlook's calendar, a named app's second window
      const next = act === 'next' ? (front ? 'Calendar - Outlook' : `${name} 2`) : title;
      const on = st.screen === 'main' ? 'the main screen' : /^\d$/.test(st.screen || '') ? `the ${st.screen}${{ 2: 'nd', 3: 'rd' }[st.screen] || 'th'} screen` : 'its screen';
      const place = winPlace(st), text = act === 'focus' ? `Would bring ${name} to the front` : act === 'top' ? (st.onTop === 'off' ? `Would stop keeping ${name} on top` : `Would keep ${name} on top`)
        : act === 'move' ? (!place ? 'Window: unknown place' : place[0] === 'full' ? `Would make ${name} fill ${on}` : place[0] === 'custom' ? `Would move ${name} to a custom place on ${on}`
          : `Would move ${name} to the ${place[1].toLowerCase()} of ${on}`)
        : act === 'next' ? `Would bring ${name}'s next window to the front: ${next}` : `Would ${act} ${front ? `the window in front: ${title}` : name}`;
      if (!place && act === 'move') { trace.push({ step: 'window', text, ok: false }); stop(); break; }
      const noNum = act === 'move' && place[0] === 'custom' && [['left', 'From left'], ['top', 'From top'], ['width', 'Width'], ['height', 'Height']].find(([k]) => mockNumField(st, k, [0, 100], 0, sample, mem) == null);
      if (noNum) { trace.push({ step: 'window', text: `Window: no number for ${noNum[1]}`, ok: false }); stop(); break; }
      gave({ step: 'window', text, ok: true }, { window: next === name ? name : `${name} · ${next}`, app: name, title: next }); break;
    }
    case 'paste': { const w = mockHeld(st.text || '{result}', mem); trace.push({ step: 'paste', text: w ? `Would paste ${w}` : 'Would replace the selection with the result', ok: true }); break; }
    case 'screenshot': {
      if (st.capture === 'region') { mem.dragged = true; trace.push({ step: 'screenshot', text: 'Would let you drag a region', ok: true }); break; }   // Try it never opens the picker
      const z = mem.size || { w: 1920, h: 1080 };
      mem.shot = st.id;
      gave({ step: 'screenshot', text: `Took a screenshot of ${shotArea(st)[2]}`, ok: true, ms: 400 },
        { picture: { thumb: mockThumb(z), w: z.w, h: z.h }, x: 0, y: 0, width: z.w, height: z.h, screen: 2, ...mockSpot('area', [0, 0, z.w, z.h]) }); break;
    }
    case 'box': {
      const r = mockBox(st, sample, mem);
      if (r) trace.push({ step: 'box', text: `Drew ${boxWord(st)} at ${r[0]}, ${r[1]} (${r[2]}×${r[3]})`, ok: true, ms: 100 });
      else { trace.push({ step: 'box', text: st.where != null ? 'Render element: no place to draw' : 'Render element: not a box', ok: false, ms: 100 }); stop(); }   // nothing gave its place, or a text
      break;
    }
    case 'click': {   // its where's spot, the part, moved by dx, dy; Try it never clicks
      const dx = mockNumField(st, 'dx', [-1e4, 1e4], 0, sample, mem), dy = dx == null ? null : mockNumField(st, 'dy', [-1e4, 1e4], 0, sample, mem);
      if (dy == null) { trace.push({ step: 'click', text: `Click: no number for ${dx == null ? 'Move right' : 'Move down'}`, ok: false }); stop(); break; }
      const s = parseSpot(mockFill(st.where, sample, mem));
      if (!s) { trace.push({ step: 'click', text: 'Click: no place to click', ok: false }); stop(); break; }
      const [x, y] = spotPoint(s, st.part, mockRound(dx), mockRound(dy));
      trace.push({ step: 'click', text: `Would ${st.button === 'right' || st.button === 'double' ? st.button : 'left'} click at ${x}, ${y}`, ok: true }); break;
    }
    case 'open': trace.push({ step: 'open', text: `Would open ${mockFill(st.url, sample, mem) || 'the page'}`, ok: true }); break;
    case 'api': {   // never sent (N31: a GET can act too), only described
      // its host as written, as pure::split_url reads it
      const m = String(st.method || 'GET').toUpperCase(), a = /^https?:\/\/([^/?#]*)/.exec(mockFill(st.url, sample, mem).trim()), host = a && a[1].replace(/:\d+$/, '');
      if (!host || !/^[A-Za-z0-9.-]+$/.test(host)) { trace.push({ step: 'api', text: 'API call: not a web address', ok: false }); stop(); break; }
      // every key it names must be here and be for this host (N84); Try it never fills one in
      const named = [...new Set(['url', 'headers', 'body'].flatMap(k => [...String(st[k] || '').matchAll(/\{key\.([a-z][a-z0-9_]*)\}/g)].map(x => x[1])))];
      const bad = named.map(n => { const k = keyOf(n); return !k || !k.has ? `API call: no key named ${n}` : !k.host ? `API call: the key ${n} has no host` : k.host.toLowerCase() !== host.toLowerCase() ? `API call: the key ${n} is only for ${k.host}` : ''; }).find(Boolean);
      // a key goes only over https (or to this PC)
      const plain = named.length && /^http:/i.test(mockFill(st.url, sample, mem).trim()) && !['127.0.0.1', 'localhost'].includes(host.toLowerCase());
      if (plain) { trace.push({ step: 'api', text: 'API call: a key goes only over https', ok: false }); stop(); break; }
      if (bad) { trace.push({ step: 'api', text: bad, ok: false }); stop(); break; }
      trace.push({ step: 'api', text: `Would send ${m} to ${host}`, ok: true });
      break;
    }
    case 'run':   // each variable in the options goes in as one quoted argument; a plain program or Store app comes to the front (pure::run_target)
      trace.push({ step: 'run', text: !st.newCopy && !String(st.args || '').trim() && /^"?shell:AppsFolder\\[^\\]*$|\.(exe|com)"?$|^[\w-]+$/i.test(String(st.command || '').trim())
        ? `Would bring ${String(st.command).trim()} to the front, or start it`
        : `Would run ${[st.command, String(st.args || '').replace(VAR_RE, (v, k) => (isDatum(k) ? `"${mockFill(v, sample, mem)}"` : v))].filter(Boolean).join(' ')}`, ok: true }); break;
    case 'keys': trace.push({ step: 'keys', text: `Would press ${parseCombos(st.keys, true).map(c => comboLabelParts(c).join(' + ')).join(', ')}`, ok: true }); break;
    // a picture reference alone copies the picture, and what a model would make what it is (engine lone)
    case 'copy': { const w = mockHeld(st.text || '{result}', mem);
      trace.push({ step: 'copy', text: w ? `Would copy ${w}` : `Would copy: ${mockFill(st.text || '{result}', sample, mem).slice(0, 200)}`, ok: true }); break; }
    case 'stop': trace.push({ step: 'stop', text: 'Stopped the pill', ok: true }); stop(); break;   // in a lane too: the whole pill ends
    case 'notify': trace.push({ step: 'notify', text: `Would show:${mockFill(st.text, sample, mem).slice(0, 200)}`, ok: true }); break;
    case 'wait': {   // saved as ms; a value from data is seconds
      const ms = mockNumField(st, 'ms', [0, 60000], 0, sample, mem, 1000);
      if (ms == null) { trace.push({ step: 'wait', text: 'Wait: no number for How long', ok: false }); stop(); break; }
      trace.push({ step: 'wait', text: `Would wait ${Math.round(ms) / 1000} s`, ok: true }); break;
    }
    case 'append': {   // the mock's Documents folder is C:\Users\me\Documents
      const f = String(st.file || '').trim();
      if (!f) { trace.push({ step: 'append', text: 'Append: no file chosen', ok: false }); stop(); break; }
      trace.push({ step: 'append', text: `Would add the text to ${/^[a-z]:\\/i.test(f) ? f : 'C:\\Users\\me\\Documents\\' + f}: ${mockFill(st.text || '{selection}', sample, mem).slice(0, 200)}`, ok: true }); break;
    }
    case 'savefile': {   // nothing is written; the mock's clipboard holds text
      let n = mockFill(st.name ?? 'Note.txt', sample, mem).trim();
      const no = !n ? 'no name' : /[\\/:]/.test(n) ? 'not a file name' : Agent.runsWhenOpened(n) ? 'not a script or program' : '';
      if (no) { trace.push({ step: 'savefile', text: `Save as a file: ${no}`, ok: false }); stop(); break; }
      // what a model would make takes its own type (text::save_name)
      const w = st.from === 'clipboard' ? '' : mockWould(st.text, mem), ext = { 'a picture': 'png', 'a video': 'mp4', 'a sound': 'mp3' }[w];
      if (ext) n = (ext === 'png' ? /\.(png|jpe?g)$/i : new RegExp(`\\.${ext}$`, 'i')).test(n) ? n : /\.txt$/i.test(n) ? `${n.slice(0, -3)}${ext}` : `${n}.${ext}`;
      if (!/\.[^.\\/]+$/.test(n)) n += '.txt';
      trace.push({ step: 'savefile', text: `Would save ${n} in ${st.folder === 'documents' ? 'Documents' : 'the folder open in Explorer'}`, ok: true }); break;
    }
    case 'rename': {   // the mock has renamed nothing yet; its new names are worked out as the engine's plan does
      if (st.action === 'undo') { trace.push({ step: 'rename', text: 'Rename files: nothing to undo', ok: false }); stop(); break; }
      const files = mockPicked(st, sample, mem), r = files.length ? mockNames(st, files, sample, mem) : 'Rename files: no files selected';
      if (typeof r === 'string') { trace.push({ step: 'rename', text: r, ok: false }); stop(); break; }
      const base = f => f.split(/[\\/]/).pop(), pairs = files.map((f, i) => [base(f), r[i]]).filter(([a, b]) => a !== b);
      gave({ step: 'rename', ok: true, text: `Would rename ${pairs.length || 'no'} file${pairs.length === 1 ? '' : 's'}${pairs.length ? ': ' : ''}${pairs.slice(0, 2).map(([a, b]) => `${a} → ${b}`).join(', ')}${pairs.length > 2 ? ', …' : ''}` },
        { names: r.join('\n') }); break;
    }
    case 'convert': {   // nothing is written or made
      const fail = text => { trace.push({ step: 'convert', text, ok: false }); stop(); };
      // one picture alone, as the engine's lone: what follows says what it would do with it
      const held = mockHeld(st.files, mem);
      if (held && held !== 'a picture') { fail(`Convert images: ${held} isn't a picture`); break; }
      const files = held ? [] : mockPicked(st, sample, mem), pics = files.filter(f => /\.(png|jpe?g|gif|bmp|tiff?|webp|heic|ico)$/i.test(f));
      if (!held && !files.length) { fail('Convert images: no files selected'); break; }
      const like = st.resize === 'same' ? mockLike(st, mem) : '';
      if (st.resize === 'same' && !like) { fail("Convert images: the picture it should match didn't run"); break; }
      // its numbers: a number or a value from data (as the engine reads them)
      const nums = [st.resize === 'long' && ['px', 'Longest side', [16, 10000], 1920], st.resize === 'pct' && ['pct', 'Scale', [1, 400], 50], st.format === 'jpg' && !held && ['quality', 'Quality', [1, 100], 90]].filter(Boolean);
      const none = nums.find(([k, , r, d]) => mockNumField(st, k, r, d, sample, mem) == null);
      if (none) { fail(`Convert images: no number for ${none[1]}`); break; }
      if (held) {
        (mem.would = mem.would || {})[st.id] = 'a picture';
        mem.lastMade = st.id;
        trace.push({ step: 'convert', text: like ? `Would resize the picture to the size of ${like}` : 'Would convert 1 picture to PNG', ok: true }); break;
      }
      if (!pics.length) { fail('Convert images: none of the files is a picture'); break; }
      const n = `${pics.length} picture${pics.length === 1 ? '' : 's'}`;
      trace.push({ step: 'convert', text: like ? `Would resize ${n} to the size of ${like}` : `Would convert ${n} to ${String(st.format || 'png').toUpperCase()}`, ok: true }); break;
    }
    case 'note': {   // as engine note_step / note_add / note_line: the picked note by its saved title (Try it doesn't look for it)
      const d = noteDo(st), show = noteShow(st), title = String(st.noteTitle || '').trim(), t = String(st.what || '').trim() || '{selection}';
      const fail = text => { trace.push({ step: 'note', text, ok: false }); stop(); }, would = mockWould(t, mem);
      if (d === 'add' && !would) {   // what it adds: nothing (an empty selection or text), else it's there; a picture needs its Screenshot
        const pic = /^\{(s[1-9]\d*)\.picture\}$/.exec(t);
        if (pic && !(mem.vals[pic[1]] || {}).picture) { fail("Note: its Screenshot didn't run"); break; }
        if (t === '{picture}' && !mem.shot) { fail('Note: add a Screenshot action first'); break; }
        if (show === 'none' && !pic && t !== '{picture}' && !mockFill(t, sample, mem).trim()) { fail('Note: nothing to add'); break; }
      }
      if (d === 'close') { trace.push({ step: 'note', text: 'Would close the note', ok: true }); break; }
      const which = st.note === 'new' ? 'a new note' : noteIdOk(st.note) ? (title ? `“${mockClip(title, 40)}”` : 'the note you picked') : 'the current note';
      trace.push({ step: 'note', ok: true, text: d === 'open' ? `Would open ${which}${show === 'panel' ? ' in the panel' : ''}`
        : `Would add ${would ? would.replace(/^a /, 'the ') : mockNamed(st.what, mem.steps || [])} to ${which}${show === 'panel' ? ' in the panel' : show === 'none' ? ' without showing it' : ''}` });
      break;
    }
    case 'ring': {   // a folder ends the pill
      const r = ((mock.settings || {}).rings || []).find(x => x.id === st.ring);
      trace.push(r ? { step: 'ring', text: `Would open the ring ${r.name ?? r.id}`, ok: true } : { step: 'ring', text: 'Open a ring: that ring is gone', ok: false }); stop(); break;
    }
    case 'bookmarks':   // it opens the folder as a sub ring, which ends the pill
      trace.push({ step: 'bookmarks', text: `Would show the bookmarks in ${bmTitle(st.folder)}`, ok: true }); stop(); break;
    case 'clipboard':   // it opens the recent copies as a sub ring, which ends the pill (how many, never what)
      trace.push({ step: 'clipboard', text: 'Would show 3 copies', ok: true }); stop(); break;
    case 'files':   // it ends the pill; with file search on, three files match
      trace.push(((mock.settings || {}).files || {}).on ? { step: 'files', text: 'Would show 3 files: Invoice October.pdf, Invoices 2026.xlsx, Invoice template.docx', ok: true }
        : { step: 'files', text: 'File search is off (Settings → File search)', ok: false }); stop(); break;
    case 'media': {
      // Output, as media::output_name: the next one, a connected output's name, or a failed line for one that isn't
      if (st.action === 'output') {
        const dev = String(st.device || '').trim(), d = dev && dev !== 'next' ? mockOutputs().find(x => x.id === dev) : null;
        trace.push(!dev || dev === 'next' ? { step: 'media', text: 'Would switch the sound to the next output', ok: true }
          : d ? { step: 'media', text: `Would switch the sound to ${d.name}`, ok: true } : { step: 'media', text: 'That sound output isn\'t connected', ok: false });
        break;
      }
      if (st.action !== 'volume') { trace.push({ step: 'media', text: `Would ${(MEDIA_SUM[st.action] || 'control the music').toLowerCase()}`, ok: true }); break; }
      // Change volume by, as the engine says it (media::dry_target): less than 0 turns down, 0 only reads
      const by = mockNumField(st, 'amount', [-100, 100], 5, sample, mem), pl = st.player || ((S.settings || {}).media || {}).player || 'now-playing';
      if (by == null) { trace.push({ step: 'media', text: 'Media: no number for Change by', ok: false }); stop(); break; }
      const who = pl === 'system' ? 'the Windows volume' : pl === 'now-playing' ? 'the playing app' : appName(pl.split(/[\\/]/).pop()).replace(/^./, c => c.toUpperCase()), n = mockRound(by);
      trace.push({ step: 'media', text: n === 0 ? `Would read the level of ${who}` : `Would turn ${n > 0 ? 'up' : 'down'} ${who} by ${Math.abs(n)}`, ok: true }); break;
    }
    case 'actions':   // one line per action, as engine's dry run words them
      for (const a of st.actions || []) trace.push({ step: 'actions', ok: true, text: a.do === 'click' ? (a.el ? `Would click ${quoted(a.el.name || a.el.role, 40)} in ${a.app}` : `Would click at ${a.at.join(', ')} in ${a.app} (position only)`)
        : a.do === 'type' ? `Would type ${a.text.length} keys in ${a.app}` : a.do === 'scroll' ? `Would scroll ${a.delta > 0 ? 'up' : 'down'} in ${a.app}` : 'Would move the mouse' });
      break;
    default: trace.push({ step: st.type, text: `Would ${((STEPS[st.type] || {}).title || st.type).toLowerCase().replace(/…$/, '')}`, ok: true });
  }
}
/* Ask AI's questions, as the engine (ask_ai_step) answers them: yes or no Yes 91%, Sort into its first choice 88%, Rate its
   middle level 70%, Find (by look or by text) the mock's box on the Screenshot 85%. One question says the single-step sentence (Ask Jev's, Find on
   screen's); more one line "Answered 3 questions" (or "2 of 3") and a line per answer under it, split by \n. Lanes as Ask
   Jev's (askLanes); an old question (id "") gives the old keys. A quick one (Answer it's) with nothing typed or selected,
   or an error, passes past the If after it that reads only its answers (mem.pass, engine run_steps); with nothing typed
   its selection is typed_text (engine ai_input). Several inputs (Looks at a list) are texts only. */
function mockAsk(st, sample, gave, trace, mem, walk, stop) {
  const by = st.model === 'jev' ? 'Jev' : modelName(st.model) || st.model, fields = {}, lines = [];
  const fields2 = Array.isArray(st.input) && st.input.length > 1;
  let of;
  if (st.quick === true && !`${mem.prompt || ''}${sample}`.trim()) { trace.push({ step: 'ai', text: "Didn't ask (nothing was typed or selected), so the pill went on", ok: true }); mem.pass = st.id; return; }
  if (!st.questions.length) { trace.push({ step: 'ai', text: 'Ask AI: add a question', ok: false }); stop(); return; }
  if (fields2 && st.input.some(t => /^\{(s[1-9]\d*\.)?picture\}$/.test(String(t).trim()))) { trace.push({ step: 'ai', text: 'Ask AI: a picture is looked at on its own', ok: false }); stop(); return; }
  for (const [i, q] of st.questions.entries()) {
    const k = qKeys(q), name = qName(q, i);
    if (!canRun(st.model, q.kind)) { lines.push({ text: `Ask AI: ${by} can't answer ${Q_KIND[q.kind][0]}; pick another model`, ok: false }); continue; }
    if (q.kind === 'find' && fields2) { lines.push({ text: `Ask AI · ${name}: Find needs a picture to look at`, ok: false }); continue; }
    if (q.kind === 'find') {
      const z = mem.vals[mem.shot];
      if (!z) { lines.push({ text: `${name} · Jev: no answer to this question`, ok: false }); continue; }
      const b = MOCK_BOX, px = (f, n) => Math.round(f * n), s = [z.x + px(b.left, z.width), z.y + px(b.top, z.height), px(b.right - b.left, z.width), px(b.bottom - b.top, z.height)];
      Object.assign(fields, { [k.found]: 'Yes', [k.conf]: 85 }, mockSpot(k.spot, s), q.id ? {} : { x: s[0], y: s[1], width: s[2], height: s[3], left: b.left, top: b.top, right: b.right, bottom: b.bottom });
      if (!q.id) mem.last.box = fields;
      of = mem.shot;
      lines.push({ text: st.questions.length === 1 ? 'Found · Confidence 85%' : `${name} · ${s[2]}×${s[3]} at ${s[0]}, ${s[1]}`, ok: true });
      continue;
    }
    const [v, c] = q.kind === 'yesno' ? ['Yes', 91] : q.kind === 'sort' ? [((q.choices || []).find(x => x.name.trim()) || { name: '' }).name, 88] : [(q.levels || [])[Math.floor(((q.levels || []).length - 1) / 2)] || '', 70];
    Object.assign(fields, { [k.v]: v, [k.conf]: c });
    if (!q.id) { mem.last.decision = v; mem.last.confidence = c + '%'; }
    lines.push({ text: `${name} · ${v} ${c}%`, ok: true });
  }
  const bad = lines.filter(l => l.ok === false), n = lines.length;
  // every question failed: the first error, and the pill ends; a quick one's first error goes on (ask_ai_fails)
  if (st.quick === true && bad.length) { trace.push({ step: 'ai', text: `${bad[0].text}, so the pill went on`, ok: false }); mem.pass = st.id; return; }
  if (bad.length === n) { trace.push({ step: 'ai', text: bad[0].text, ok: false }); stop(); return; }
  if (askLanes(st)) {
    // yes, 91 % sure: the yes lane when Sure at is 91 or less (a model on this PC has no Sure at); under it Not sure, the no way
    const yes = st.model !== 'jev' || (st.sure ?? 80) <= 91, side = yes ? 'yes' : 'no';
    gave({ step: 'ai', text: `${yes ? `Yes, ${by} is 91% sure` : 'Not sure'}, ${mockThen(st, side, mem)}`, ok: true, ms: 240 }, fields, of);
    walk(st[side + 'Steps'], side + 'Steps');
    return;
  }
  const text = n === 1 ? lines[0].text : [bad.length ? `Answered ${n - bad.length} of ${n} questions` : `Answered ${n} questions`, ...lines.map(l => l.text)].join('\n');
  gave({ step: 'ai', text, ok: true, ms: 1400 }, fields, of);
}
/* An answer's lane, as the engine's (an If's, a yes or no Input's): its line (say gets what ran after the answer, mockThen),
   then its lane; the pill goes on after it unless a Stop in the lane ended it */
function mockOutcome(st, hit, say, mem, walk) {
  const side = hit ? 'yes' : 'no';
  say(mockThen(st, side, mem));
  walk(st[side + 'Steps'], side + 'Steps');
}
/* What ran after a deciding step's answer, the end of its line as the engine's then_line: Try it up to a step in its other lane
   took that lane (mem.via); up to a step outside its lanes none runs (mem.upTo); else its lane when it has steps, or the pill
   went on. */
function mockThen(st, side, mem) {
  const steps = s => `the ${s} actions`;
  if (mem.via && mem.via !== side + 'Steps') return `but ${steps(mem.via.slice(0, -5))} ran to reach your action`;
  return (mem.via || !mem.upTo) && (st[side + 'Steps'] || []).length ? `so ${steps(side)} ran` : 'so the pill went on';
}
/* Why an If answered so, as text::condition_why: its source by name and the test in the past tense; the mock's panel is closed,
   Chrome is in front, no file is there, the clock is this one */
const MOCK_SUBJECT = { selection: 'the selected text', prompt: 'what you typed', clipboard: 'the clipboard', result: 'the result', link: 'the link',
  date: "today's date", files: 'the selected files', app: 'the app in front', site: "the page's site", title: 'the window title', time: 'the time' };
// Try it's press has no page address (engine sample_press: Press::empty), so a site is in no list
const MOCK_SITE = '';
const MOCK_FIELD = { answer: 'the AI answer', text: 'the text', choice: 'your choice', decision: "Jev's answer", confidence: 'the confidence' };
function mockBecause(st, hit, sample, mem) {
  const src = ifSource(st), t = st.test || 'contains', was = hit ? 'was' : "wasn't", n = String(st.n ?? '').trim(), d = new Date(), two = x => String(x).padStart(2, '0');
  if (src === 'panel') return 'the chat panel was closed';
  if (src === 'app' && (t === 'is' || t === 'is-not')) return 'the app in front was Google Chrome';
  if (src === 'site' && (t === 'is' || t === 'is-not')) return !MOCK_SITE ? 'no page address was known' : hit === (t === 'is') ? 'the page was one of those sites' : "the page wasn't one of those sites";   // (Try it never names a site)
  if (src === 'time' && t === 'weekday') return `today was ${d.toLocaleDateString('en-US', { weekday: 'long' })}`;
  if (src === 'time' && t === 'between') return `the time was ${two(d.getHours())}:${two(d.getMinutes())}`;
  if (src === 'file') return `${mockFill(st.path, sample, mem).trim().split(/[\\/]/).pop() || 'the file'} ${hit === (t === 'exists') ? 'was there' : "wasn't there"}`;
  const r = parseRef(src), pct = pctSource(src) || (r && /_confidence$/.test(r.key)) ? '%' : '';
  // an Ask AI question's answer by its name, its confidence "<name> · Confidence" (engine question_named)
  const ask = r && (mem.steps || []).find(s => s.id === r.id && isDecide(s)), qi = ask ? ask.questions.findIndex(q => q && q.id && (r.key === q.id || r.key === q.id + '_confidence')) : -1;
  const qn = qi >= 0 ? (String(ask.questions[qi].name || '').trim() || `Question ${qi + 1}`) + (r.key.endsWith('_confidence') ? ' · Confidence' : '') : '';
  const who = MOCK_SUBJECT[src] || qn || (r ? MOCK_FIELD[r.key] || 'the value' : (setStepOf(src) || { name: src }).name);
  const vs = (st.values || []).filter(Boolean).map(v => `“${v}”`), words = vs.length > 1 ? `${vs.slice(0, -1).join(', ')} or ${vs[vs.length - 1]}` : vs[0], k = parseInt(n, 10) || 0;
  const how = t === 'is' ? (words ? `${was} ${words}` : 'had no words to look for') : t === 'at-least' ? `${was} at least ${n}${pct}`
    : t === 'contains' || t === 'not-contains' ? (words ? `${hit !== (t === 'not-contains') ? 'contained' : "didn't contain"} ${words}` : 'had no words to look for')
    : t === 'regex' ? (hit ? 'matched the pattern' : "didn't match the pattern") : t === 'link' ? `${was} a link` : t === 'email' ? `${was} an email address`
    : t === 'number' ? `${was} a number` : t === 'empty' ? `${was} empty` : t === 'longer' || t === 'shorter' ? `${was} ${t} than ${k} character${k === 1 ? '' : 's'}`
    : t === 'above' || t === 'below' ? `${was} ${t} ${n}${pct}` : t === 'equals' ? `${was} ${n}${pct}` : '';
  return `${who} ${how}`;
}
/* An If's test in the mock: true / false, or why it can't run. The panel is closed, Chrome is in front ("Inbox - Outlook" its
   title), no file is there, the clock is this one */
const mockBare = x => String(x).trim().replace(/[.!?"'“”‘’\s]+$/, '').replace(/^["'“”‘’\s]+/, '').toLowerCase();
const mockNum = x => { const t = String(x).trim().replace(/%$/, '').replace(/[\s\u00a0\u202f]/g, '').replace(/\u2212/g, '-'), u = (t.match(/,/g) || []).length === 1 && !t.includes('.') ? t.replace(',', '.') : t; return u !== '' && isFinite(+u) ? +u : null; };
// text::clip: at most n UTF-16 units, whole characters, then "…"
const mockClip = (s, n) => { if (s.length <= n) return s; let out = ''; for (const c of s) { if (out.length + c.length > n) break; out += c; } return out + '…'; };
/* pure::first_number: a text's first number, any script's decimal digits; one point or comma alone is the decimal point,
   several of one kind group thousands, with both the last kind is the decimal point; a minus right before it counts */
const MOCK_ZEROS = [0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0xFF10];
function mockFirstNumber(s) {
  const cs = [...String(s)].map(c => {
    if ('.\u066B\uFF0E'.includes(c)) return '.';
    if (',\u066C\uFF0C'.includes(c)) return ',';
    if ('-\u2212\uFF0D'.includes(c)) return '-';
    const u = c.codePointAt(0), z = MOCK_ZEROS.find(z => u >= z && u < z + 10);
    return z == null ? 'x' : String(u - z);
  });
  const dig = c => c >= '0' && c <= '9', sep = c => c === '.' || c === ',';
  const start = cs.findIndex(dig);
  if (start < 0) return null;
  let end = start;
  while (end < cs.length && (dig(cs[end]) || (sep(cs[end]) && end + 1 < cs.length && dig(cs[end + 1])))) end++;
  const run = cs.slice(start, end), dots = run.filter(c => c === '.').length, commas = run.filter(c => c === ',').length;
  const dec = !dots && !commas ? null : !dots || !commas ? (dots + commas === 1 ? (dots ? '.' : ',') : null) : run.slice().reverse().find(sep);
  const point = dec ? run.lastIndexOf(dec) : -1;
  return parseFloat((start > 0 && cs[start - 1] === '-' ? '-' : '') + run.filter((c, i) => dig(c) || i === point).map(c => (c === ',' ? '.' : c)).join(''));
}
/* Exec::number: a number field kept within min-max, `def` when none is given; data's number × `per` (Wait's seconds as ms).
   null: data with no number (the caller names the field and stops) */
function mockNumField(st, key, [min, max], def, sample, mem, per = 1) {
  const v = st[key], data = typeof v === 'string' && v.includes('{');
  const n = typeof v === 'number' ? v : data ? mockFirstNumber(mockFill(v, sample, mem)) : v == null ? null : mockFirstNumber(v);
  if (data && n == null) return null;
  return Math.min(max, Math.max(min, n == null ? def : data ? n * per : n));
}
// a number test's number from data: the condition with its first number in place, or why there is none (engine if_step)
function mockDataN(c, sample, mem) {
  if (!(typeof c.n === 'string' && c.n.includes('{') && ['longer', 'shorter', 'above', 'below', 'equals', 'at-least'].includes(c.test))) return c;
  const d = mockFirstNumber(mockFill(c.n, sample, mem));
  return d == null ? 'If: no number to compare with' : { ...c, n: d };
}
// Rust's round: halves away from zero
const mockRound = n => Math.sign(n) * Math.round(Math.abs(n));
function mockTest(st, sample, mem) {
  const src = ifSource(st), t = st.test || 'contains', unknown = `If: unknown test ${t}`;
  if (src === 'panel') return t === 'open' || t === 'closed' ? t === 'closed' : unknown;
  if (src === 'file') return t !== 'exists' && t !== 'missing' ? unknown : String(st.path || '').trim() ? t === 'missing' : 'If: no file chosen';
  if (src === 'app' && (t === 'is' || t === 'is-not')) return normApps(st.apps).includes('chrome.exe') === (t === 'is');
  if (src === 'site' && (t === 'is' || t === 'is-not')) return siteIn(st.sites, MOCK_SITE) === (t === 'is');
  if (src === 'time' && (t === 'weekday' || t === 'between')) {
    const d = new Date(), now = d.getHours() * 60 + d.getMinutes(), min = x => (HHMM.test(x || '') ? +x.split(':')[0] * 60 + +x.split(':')[1] : NaN);
    if (t === 'weekday') return (st.days || []).includes(WEEK[(d.getDay() + 6) % 7]);
    const from = min(st.from), to = min(st.to);
    return !isFinite(from) || !isFinite(to) ? 'If: not a time (HH:MM)' : from < to ? from <= now && now < to : from > to ? now >= from || now < to : false;
  }
  const s = src === 'title' ? 'Inbox - Outlook' : mem.names && src in mem.names ? mem.names[src] : mockFill(`{${src}}`, sample, mem).replace(/^\{.*\}$/, ''), trimmed = s.trim();
  switch (t) {
    case 'contains': case 'not-contains': return (st.values || []).some(v => v && s.toLowerCase().includes(String(v).toLowerCase())) !== (t === 'not-contains');
    case 'regex': try { const p = String(st.pattern || ''), m = /^([a-zA-Z]+)\)/.exec(p); return new RegExp(m ? p.slice(m[0].length) : p, m && m[1].includes('i') ? 'i' : '').test(s); } catch (e) { return 'If text: the pattern doesn’t work'; }
    case 'link': return /^(https?:\/\/|www\.)\S+$/i.test(trimmed);
    case 'email': return /^[\w.!#$%&'*+/=?^{|}~-]+@[\w-]+(\.[\w-]+)*\.\w{2,}$/.test(trimmed);
    case 'number': return mockNum(trimmed) != null;
    case 'empty': return !trimmed;
    // a yes/no datum's "is Yes": the whole text, any case, without the quotes or end mark a model may add (text.rs bare)
    case 'is': return (st.values || []).some(v => mockBare(v) && mockBare(v) === mockBare(s));
    case 'longer': case 'shorter': return t === 'longer' ? s.length > (parseInt(st.n, 10) || 0) : s.length < (parseInt(st.n, 10) || 0);
    case 'above': case 'below': case 'equals': case 'at-least': {
      const k = mockNum(st.n == null ? '' : st.n), v = mockNum(s), same = Math.abs(v - k) <= 1e-9 * Math.max(1, Math.abs(k));
      return k == null ? 'If text: no number to compare with' : v != null && (t === 'above' ? v > k : t === 'below' ? v < k : t === 'at-least' ? v > k || same : same);
    }
    default: return `If text: unknown test ${t}`;
  }
}
/* Text in the mock: the ops a browser does in a line, the rest as they came (only the engine runs them) */
// the mock's notes (op notes), newest first; the empty one is the current note just opened
const MOCK_NOTES = [{ id: '9f2c4a7b1e3d5068', title: 'Groceries' }, { id: '3a7e9c1b5d2f4086', title: 'Trip to Rome' }, { id: 'c41d8e2a6b9f0357', title: 'Купить подарок Ане' },
  { id: '0b6f3d9a2c8e4171', title: '' }];
// engine named_what: what a Note step adds, said plainly (a built-in, a Set a value's or a question's name, a step's field)
const NAMED_BUILTIN = { selection: 'the selection', picture: 'the screenshot', prompt: 'what you typed', clipboard: 'the clipboard', result: 'the result' };
const NAMED_FIELD = { 'ai.answer': 'the AI answer', 'screenshot.picture': 'the screenshot', 'transform.text': 'the changed text', 'readfile.text': 'the file’s text',
  'ask.choice': 'your choice', 'window.window': 'the window' };
function mockNamed(what, steps) {
  const t = String(what || '').trim();
  if (!t) return 'the selection';
  const m = /^\{([\s\S]*)\}$/.exec(t);
  if (!m) return 'the text';
  const name = m[1];
  if (NAMED_BUILTIN[name]) return NAMED_BUILTIN[name];
  const set = steps.find(s => s.type === 'set' && setNameOk(String(s.name || '').trim()) && setId(String(s.name || '').trim()) === name);
  if (set) return String(set.name).trim();
  const r = /^(s[1-9]\d*)\.(.+)$/.exec(name), s = r && steps.find(x => x.id === r[1]);
  if (!s) return 'the text';
  const qs = Array.isArray(s.questions) ? s.questions : [];
  for (let i = 0; i < qs.length; i++) {
    const qid = String((qs[i] || {}).id || ''), qn = String((qs[i] || {}).name || '').trim() || `Question ${i + 1}`;
    if (qid && r[2] === qid) return qn;
    if (qid && r[2] === qid + '_confidence') return `${qn} · Confidence`;
  }
  if (s.type === 'set' && r[2] === 'value') return String(s.name || '').trim() || 'the text';
  return NAMED_FIELD[`${s.type}.${r[2]}`] || 'the text';
}
const mockNotes = () =>JSON.parse(JSON.stringify((window.rondellMock || {}).notes || MOCK_NOTES));
const MOCK_FILE = '- Buy milk\n- Call Anna about the trip\n- Send the invoice\n- Book the dentist';
// Read text's reading of the mock's screenshot
const MOCK_OCR = 'Invoice 2041\nDue 14 November';
// The files Rename files and Convert images work on: their files' lines (empty: {files}); the mock's {files} are three pictures
const MOCK_PICS = ['C:\\Users\\me\\Pictures\\IMG_0412.jpg', 'C:\\Users\\me\\Pictures\\IMG_0413.jpg', 'C:\\Users\\me\\Pictures\\Beach.png'];
const mockPicked = (st, sample, mem) => mockFill(st.files || '{files}', sample, { ...mem, last: { files: MOCK_PICS.join('\n'), ...mem.last } })
  .split(/\r?\n/).map(x => x.trim()).filter(Boolean);
/* Rename files' new names, as the engine's plan: a pattern ({name} {n} {date} {ext}; without {ext} the extension stays; empty:
   {name}), find and replace in the name without its extension, or an earlier step's names one per file (one without an
   extension keeps the file's). A name another file of the run gets takes " (2)", " (3)" … (any case). An error is its message */
function mockNames(st, files, sample, mem) {
  const r = mockPlan(st, files, sample, mem);
  if (typeof r === 'string') return r;
  const used = new Set(), own = files.map(f => f.split(/[\\/]/).pop());
  return r.map((n, i) => {
    const dot = n.lastIndexOf('.'), [b, e] = dot > 0 ? [n.slice(0, dot), n.slice(dot)] : [n, ''];
    let out = n;
    for (let k = 2; used.has(out.toLowerCase()) && out !== own[i]; k++) out = `${b} (${k})${e}`;
    used.add(out.toLowerCase());
    return out;
  });
}
function mockPlan(st, files, sample, mem) {
  const d = new Date(), two = x => String(x).padStart(2, '0'), date = `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  const parts = f => { const b = f.split(/[\\/]/).pop(), i = b.lastIndexOf('.'); return i > 0 ? [b.slice(0, i), b.slice(i + 1)] : [b, '']; };
  const withExt = (n, ext) => (ext ? `${n}.${ext}` : n);
  if (st.how === 'ai') {
    const names = mockFill(st.names ?? '{result}', sample, mem).split(/\r?\n/).map(x => x.trim()).filter(Boolean);
    const s = k => (k === 1 ? '' : 's');
    return names.length !== files.length ? `Rename files: ${names.length} name${s(names.length)} for ${files.length} file${s(files.length)}`
      : names.map((n, i) => (n.lastIndexOf('.') > 0 ? n : withExt(n, parts(files[i])[1])));
  }
  if (st.how === 'replace') {
    const find = String(st.find || ''), to = String(st.replace || '');
    if (!find) return 'Rename files: nothing to find';
    let re = null;
    if (st.regex) { try { re = new RegExp(find.replace(/^i\)/, ''), /^i\)/.test(find) ? 'gi' : 'g'); } catch (e) { return 'Rename files: the pattern doesn’t work'; } }
    return files.map(f => { const [n, ext] = parts(f); return withExt(re ? n.replace(re, to) : n.split(find).join(to), ext); });
  }
  // its own tokens stay for the plan; other references are filled in. {n} counts from Start at (a number or a value from data)
  const p = String(st.pattern || '{name}').replace(/\{(?!(?:name|n|date|ext)\})([^{}]+)\}/g, m => mockFill(m, sample, mem));
  const start = p.includes('{n}') ? mockNumField(st, 'start', [0, 1e9], 1, sample, mem) : 1;
  if (start == null) return 'Rename files: no number for Start at';
  return files.map((f, i) => {
    const [name, ext] = parts(f), out = p.replace(/\{(name|n|date|ext)\}/g, (m, k) => ({ name, n: String(Math.round(start) + i), date, ext })[k]);
    return /\{ext\}/.test(p) ? out : withExt(out, ext);
  });
}
function mockText(st, t) {
  const lines = t.split('\n');
  switch (st.op || '') {
    case 'upper': return { text: t.toUpperCase() };
    case 'lower': return { text: t.toLowerCase() };
    case 'title': return { text: t.toLowerCase().replace(/(^|\s)(\S)/g, (m, a, b) => a + b.toUpperCase()) };
    case 'sentence': return { text: t.toLowerCase().replace(/(^\s*|[.!?]\s+)(\S)/g, (m, a, b) => a + b.toUpperCase()) };
    case 'trim': return { text: t.trim() };
    case 'sort': return { text: [...lines].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' })).join('\n') };
    case 'dedupe': return { text: lines.filter((l, i) => lines.indexOf(l) === i).join('\n') };
    case 'random': return lines.some(l => l.trim()) ? { text: lines.find(l => l.trim()) } : { error: 'Text: no lines to pick from' };
    case 'base64': return { text: btoa(unescape(encodeURIComponent(t))) };
    case 'urlencode': return { text: encodeURIComponent(t).replace(/[!'()*]/g, c => '%' + c.charCodeAt(0).toString(16).toUpperCase()) };
    case 'replace': return st.find ? { text: t.split(st.find).join(st.with || '') } : { error: 'Text: nothing to find' };
    case 'extract': {
      const re = { email: /[\w.!#$%&'*+/=?^{|}~-]+@[\w-]+(?:\.[\w-]+)*\.\w{2,}/g, number: /-?\d+(?:[.,]\d+)*/g }[st.what] || /https?:\/\/[^\s"'<>()]+/gi;
      return { text: (t.match(re) || []).map(l => (re.flags.includes('i') ? l.replace(/[.,;:!?]+$/, '') : l)).join('\n') };
    }
    case '': return { error: 'Text: choose what to do' };
    default: return { text: t };
  }
}
/* A template as the engine fills it in, for the mock: references from what the run gave, the old names, the sample (and
   for {prompt} what Run's popover had, else the sample) */
const MOCK_CLIP = 'their going to the meeting tomorow, i think its at 3 but not sure';   // the mock's clipboard
const mockFill = (s, sample, mem) => String(s || '').replace(VAR_RE, (all, v) => {
  if (keyRef(v)) return '';   // a key is filled in only as an API call sends (never in Try it)
  if (!VARS[v] && !parseRef(v)) return mem.names && v in mem.names ? mem.names[v] : all;   // a Set a value's id; any other name stays
  const r = parseRef(v), x = r ? (mem.vals[r.id] || {})[r.key] : v === 'prompt' ? (mem.prompt != null ? mem.prompt : sample) : v === 'selection' ? sample : mem.last[v];
  return x == null || typeof x === 'object' ? '' : String(x);
});
/* A spot as the engine gives it: the text "812, 340, 160, 48" under k and its parts beside it (k_cx …) */
const mockSpot = (k, s) => ({ [k]: s.join(', '), ...Object.fromEntries(Object.entries(spotParts(s)).map(([p, v]) => [`${k}_${p}`, v])) });
/* Where the mock's Render element draws, in screen pixels [x, y, width, height]; null when it has no place */
function mockBox(st, sample, mem) {
  const num = v => { const t = mockFill(v, sample, mem).trim(); return t !== '' && isFinite(+t) ? +t : NaN; };
  let r;
  if (st.where != null) r = parseSpot(mockFill(st.where, sample, mem)) || [NaN];
  else if (boxV2(st)) {
    r = BOX_KEYS.map(k => num(st[k]));
    const z = st.units === 'shot' && mem.vals[st.of || mem.shot];
    if (st.units === 'shot') r = z ? [z.x + r[0] * z.width, z.y + r[1] * z.height, r[2] * z.width, r[3] * z.height] : [NaN];
  } else if (boxLegacy(st) === 'jev') { const b = mem.last.box; r = b ? [b.x, b.y, b.width, b.height] : [NaN]; }
  else if (boxLegacy(st) === 'spot') { const [l, t, rr, b] = boxSpot(st); r = [l, t, rr - l, b - t]; }
  else r = [NaN];
  return r.length === 4 && r.every(isFinite) && r[2] > 0 && r[3] > 0 ? r.map(Math.round) : null;
}
/* The built-in models as core::builtin::status reports them (Rondell.models.json's entries). Tests can start some
   installed or running: window.rondellMock = { builtin: { installed: [ids], running: id } }; builtinFail: downloads fail;
   voiceHears: the languages Voice input hears. */
const MOCK_BI = {}, MOCK_DL = {};   // per model: {state, got, error}; running downloads
const MOCK_CATALOG = [
  ['qwen3.5-4b', 'Qwen3.5 4B', 'general', 3413361504], ['qwen3.5-2b', 'Qwen3.5 2B', 'general-light', 1949063104],
  ['qwen3.5-0.8b', 'Qwen3.5 0.8B', 'minimal', 737504352], ['multilingual-e5-small', 'Multilingual E5 small', 'embed', 132439008],
  ['nemotron-3.5-asr-560ms', 'Voice input', 'voice', 475271763],
];
const MOCK_RERANK_BYTES = 438376864;   // file search's reranker: no row of its own, the embedding model's download brings it
const MOCK_PROJ_BYTES = 668227264;     // the 2B's vision projector (o.textOnly: its model file here without it)
const MOCK_VOICE_DISK = 672873412;     // Voice input installed: its unpacked folder and own runtime (disk; bytes is the archive)
// what a call through the Antigravity CLI fails with (antigravity.rs Fail::text), by window.rondellMock.antigravity; '' signed in
const mockAgyError = opts => (opts.antigravity === 'in' ? '' : opts.antigravity === 'out' ? "Antigravity CLI isn't signed in: run agy in a terminal" : "Antigravity CLI wasn't found");
function mockBuiltin(opts) {
  const o = opts.builtin || {}, installed = o.installed || [];
  const filesOn = !!(((mock.settings || {}).files || {}).on);
  const models = MOCK_CATALOG.map(([id, name, role, catBytes]) => {
    const bytes = catBytes + (role === 'embed' && filesOn ? MOCK_RERANK_BYTES : 0);   // the row is file search's download while it's on
    const s = MOCK_BI[id] || (installed.includes(id) ? { state: 'installed' }
      : (o.textOnly || []).includes(id) ? { state: 'partial', got: catBytes - MOCK_PROJ_BYTES } : { state: 'none' });
    const got = s.state === 'installed' ? bytes : s.got || 0;
    return { id, name, role, bytes, minRamGb: { general: 16, 'general-light': 8 }[role] || 4, license: role === 'embed' ? 'MIT' : role === 'voice' ? 'OpenMDW-1.1' : 'Apache-2.0',
      licenseUrl: `https://huggingface.co/${role === 'embed' ? 'intfloat/multilingual-e5-small' : role === 'voice' ? 'nvidia/nemotron-3.5-asr-streaming-0.6b' : 'Qwen/' + name.replace(' ', '-') + '/blob/main/LICENSE'}`,
      vision: role !== 'embed' && role !== 'voice', state: s.state, got, total: bytes, error: s.error || '', running: o.running === id && s.state === 'installed',
      ...(role === 'voice' && s.state === 'installed' ? { disk: MOCK_VOICE_DISK } : {}) };
  });
  // Voice input's languages: the user's (else Windows'), split by what the model hears (opts.voiceHears overrides)
  const mine = ((mock.settings || {}).languages || []).length ? mock.settings.languages : opts.languages || ['de', 'en'];
  const hears = opts.voiceHears || ['en', 'de', 'fr', 'es', 'it', 'pt', 'nl', 'sv', 'da', 'nb', 'fi', 'pl', 'cs', 'ru', 'uk'];
  models.find(m => m.role === 'voice').languages = { covered: mine.filter(c => hears.includes(c)), missing: mine.filter(c => !hears.includes(c)) };
  const runningM = models.find(m => m.running);
  // The small model for Rondell's own jobs: this PC's pick (the 2B), else the 0.8B when only that is here
  // (its model file is enough, as in Rust)
  const here = id => models.find(m => m.id === id).state === 'installed' || (o.textOnly || []).includes(id);
  const small = !here('qwen3.5-2b') && here('qwen3.5-0.8b') ? 'qwen3.5-0.8b' : 'qwen3.5-2b';
  return {
    op: 'builtinStatus', ok: true, models, recommended: 'qwen3.5-4b', small,
    runtime: { name: 'llama.cpp', tag: 'b12008', bytes: 32010496, installed: !!(MOCK_BI.runtime || installed.length), license: 'MIT',
      licenseUrl: 'https://github.com/ggml-org/llama.cpp/blob/b12008/LICENSE', running: runningM ? { model: runningM.id, ready: true } : null },
    hw: { ramGb: 63.7, gpu: 'NVIDIA GeForce RTX 4070', vramGb: 12, avx2: true },
    dir: ((mock.settings || {}).builtin || {}).modelsDir || 'C:\\Users\\you\\AppData\\Local\\Rondell\\models', defaultDir: 'C:\\Users\\you\\AppData\\Local\\Rondell\\models',
    shared: !!((mock.settings || {}).builtin || {}).modelsDir,
    notices: 'Built-in models: third-party notices\n\nllama.cpp (llama-server and the ggml libraries)\nMIT License\n\nCopyright (c) 2023-2026 The ggml authors\n…',
  };
}
/* File search as core::files::status_json reports it. Tests can set window.rondellMock = { files: {state, files, read,
   embedded, why, found, error} }; the embedding model is ready once it's installed (builtin above); rerankMissing: an
   installed embedding model without the reranker, which its next download fetches. */
const MOCK_FS = { paused: false, deleted: false, built: false, rerank: false, demoed: false };
/* One state to show (window.rondellMock.filesDemo, or #files=<state>): file search starts on and the indexer holds
   there (f: its counts, x: the reply's phase and progress); Pause and Resume still work */
const FILES_DEMO = {
  off: {},
  walking: { f: { state: 'walking', found: 12400, level: 'high', why: null } },
  reading: { f: { level: 'high', why: null } },
  embedding: { f: { level: 'high', why: null }, x: { phase: 'embedding', done: 12340, total: 50000 } },
  ocr: { f: { level: 'high', why: null }, x: { phase: 'ocr', done: 120, total: 800 } },
  describing: { f: { level: 'high', why: null }, x: { phase: 'describing', done: 40, total: 800 } },
  low: { x: { phase: 'embedding', done: 12340, total: 50000 } },
  waiting: { f: { state: 'paused', why: 'fullscreen', level: 'off' }, x: { phase: 'embedding', done: 12340, total: 50000 } },
  paused: { x: { phase: 'embedding', done: 12340, total: 50000 } },
  download: { f: { state: 'done', read: 50000, level: '', why: null } },
  error: { f: { state: 'error', error: "Couldn't open the index: the disk is full" } },
  done: { f: { state: 'done', read: 50000, embedded: 50000, level: '', why: null }, x: { waitModel: null } },
};
const filesDemo = opts => opts.filesDemo || (location.hash.match(/(?:^|[#&])files=(\w+)/) || [])[1] || '';
// diag::report: the versions, then the log's tail with paths and the user's name scrubbed
const MOCK_DIAGNOSTICS = ['Rondell 0.1.0 (test build)', 'Windows 11 24H2, build 26100.4652', 'WebView2 141.0.3537.71', '',
  'Log (last 200 lines):', '12:04:31 started', '12:04:31 settings: loaded <path>', '12:05:02 update: offline', ''].join('\n');
function mockFiles(opts) {
  const on = !!(((mock.settings || {}).files || {}).on);
  const demo = FILES_DEMO[filesDemo(opts)] || {};
  if (filesDemo(opts) === 'paused' && !MOCK_FS.demoed) MOCK_FS.paused = MOCK_FS.demoed = true;
  // By default slowly, while you work (the low pace)
  const f = { state: 'indexing', files: 50000, read: 31000, embedded: 12340, found: 0, why: 'working', level: 'low', rate: 3, error: '', ...demo.f, ...(opts.files || {}) };
  const e5 = mockBuiltin(opts).models.find(m => m.role === 'embed');
  if (MOCK_FS.paused) Object.assign(f, { state: 'paused', why: 'paused', level: '' });
  else if (f.why === 'paused') Object.assign(f, { state: 'indexing', why: null, level: 'high' });
  if (MOCK_FS.deleted) Object.assign(f, { state: 'walking', files: 0, read: 0, embedded: 0, found: 1200, why: null, level: 'high' });
  // The index is there once file search has been on (and stays when it's turned off), until it's deleted
  if (on) MOCK_FS.built = true;
  // bytes: what's still to fetch of the embedding model and the reranker that downloads with it
  // here, and not switched off under Built-in models
  const here = e5.state === 'installed' || ((opts.builtin || {}).installed || []).includes(e5.id);
  const off = here && (((mock.settings || {}).builtin || {}).off || []).includes(e5.id), ready = here && !off;
  const rerank = MOCK_FS.rerank || here && !opts.rerankMissing, catBytes = e5.bytes - (on ? MOCK_RERANK_BYTES : 0);
  // The phase and its own progress, as status_json works them out
  const [phase, done, total] = f.state === 'walking' ? ['walking', f.found, 0] : f.state === 'done' ? ['done', f.files, f.files]
    : ready && f.embedded < f.files ? ['embedding', f.embedded, f.files] : f.read < f.files ? ['reading', f.read, f.files] : ['done', f.files, f.files];
  return {
    op: 'filesStatus', on, ...f, state: on ? f.state : 'off', paused: MOCK_FS.paused, bytes: MOCK_FS.built && !MOCK_FS.deleted ? 48e6 : 0,
    phase, done, total, waitModel: on && !ready && !off && f.files ? e5.id : null, ...demo.x,
    home: 'C:\\Users\\me', model: { id: e5.id, name: e5.name, bytes: (ready ? 0 : catBytes) + (rerank ? 0 : MOCK_RERANK_BYTES), ready, complete: ready && rerank, off,
      download: MOCK_DL[e5.id] ? { phase: 'model', got: e5.got, total: e5.total } : null, error: e5.error },
  };
}
// filesWhy's answer for a path under the mock's home folder: a program's folder, a skipped one, name only, or indexed
function mockWhy(m) {
  const path = String(m.path || ''), low = path.toLowerCase(), home = 'c:\\users\\me';
  const out = { op: 'filesWhy', id: m.id, path, on: !!(((mock.settings || {}).files || {}).on) };
  const cut = (dir) => path.slice(0, low.indexOf(dir) + dir.length - 1);
  if (low !== home && !low.startsWith(home + '\\')) return { ...out, why: 'outside' };
  if (low.includes('\\appdata\\')) return { ...out, why: 'program', rule: 'folderName', at: cut('\\appdata\\') };
  if (low.includes('\\node_modules\\')) return { ...out, why: 'skipped', rule: 'folderName', at: cut('\\node_modules\\') };
  if (/\.(exe|msi|log)$/.test(low)) return { ...out, why: 'nameOnly', state: 'done' };
  return { ...out, why: 'indexed', state: 'done' };
}
/* Show bookmarks' made-up browsers (core's bookmarks reader): one tree for all, Firefox with its Bookmarks menu and no
   Mobile bookmarks. rondellMock.bookmarks replaces the op bookmarks reply's sources and default; bookmarkCopyError fails a copy */
const MOCK_BM = (() => {
  const page = (title, url) => ({ title, url }), dir = (title, items) => ({ title, items });
  const recipes = [dir('Italian', [dir('Pasta', [page('Carbonara', 'https://pasta.example/carbonara'), page('Cacio e pepe', 'https://pasta.example/cacio')]),
    page('Risotto', 'https://italian.example/risotto'), page('Tiramisu', 'https://italian.example/tiramisu'), page('Focaccia', 'https://italian.example/focaccia')]),
  ...['Pancakes', 'Banana bread', 'Ramen', 'Shakshuka', 'Pad thai', 'Falafel', 'Chili', 'Gazpacho', 'Paella', 'Pho', 'Tacos', 'Lasagna'].map((t, i) => page(t, `https://recipes.example/${i + 1}`))];
  return {
    bar: dir('Bookmarks bar', [dir('Recipes', recipes), dir('Work', [page('Calendar', 'https://calendar.example'), page('Tickets', 'https://tickets.example')]),
      dir('Reading list', [page('Long read', 'https://news.example/long-read')]), page('GitHub', 'https://github.com')]),
    other: dir('Other bookmarks', [page('Weather', 'https://weather.example')]),
    mobile: dir('Mobile bookmarks', [page('Maps', 'https://maps.example')]),
    menu: dir('Bookmarks menu', [page('Mozilla', 'https://www.mozilla.org')]),
  };
})();
const bmEsc = t => t.replace(/%/g, '%25').replace(/[/]/g, '%2F');
// a source's folders in tree order: [{path, title, depth}]
function mockBmFolders(roots) {
  const out = [], walk = (f, path, depth) => { out.push({ path, title: f.title, depth }); f.items.filter(x => x.items).forEach(x => walk(x, `${path}/${bmEsc(x.title)}`, depth + 1)); };
  roots.forEach(k => walk(MOCK_BM[k], k, 0));
  return out;
}
// a folder's items as bookmarkCopy sends them: sub folders to depth 3, deeper ones empty
function mockBmItems(f, path, depth) {
  return f.items.map(x => (x.items ? { title: x.title, folder: `${path}/${bmEsc(x.title)}`, items: depth < 3 ? mockBmItems(x, `${path}/${bmEsc(x.title)}`, depth + 1) : [] } : { ...x }));
}
const mockBmSources = () => [{ id: 'chrome:Default', name: 'Chrome · Personal', roots: ['bar', 'other', 'mobile'] }, { id: 'chrome:Profile 1', name: 'Chrome · Work', roots: ['bar', 'other', 'mobile'] },
  { id: 'edge:Default', name: 'Edge', roots: ['bar', 'other', 'mobile'] }, { id: 'firefox:abc123.default-release', name: 'Firefox', roots: ['bar', 'menu', 'other'] }]
  .map(({ roots, ...s }) => ({ ...s, folders: mockBmFolders(roots) }));
// A German keyboard's symbol keys (keys::sc_label on that layout; ´ and ^ are dead keys)
const MOCK_KEY_LABELS = { sc00C: 'ß', sc00D: '´', sc01A: 'Ü', sc01B: '+', sc027: 'Ö', sc028: 'Ä', sc029: '^', sc02B: '#', sc033: ',', sc034: '.', sc035: '-', sc056: '<' };
const mock = {
  settings: null, icons: [], focused: false,
  handle(m) {
    const reply = r => setTimeout(() => window.settingsHost(r), 40);
    const opts = window.rondellMock || {};
    const env = opts.env || MOCK_ENV;
    switch (m.op) {
      case 'load': {
        const d = clone(opts.defaults || FALLBACK_DEFAULTS);
        const err = opts.loadError || (/(^|[#&])mock=loaderror\b/.test(location.hash) ? 'C:\\Users\\you\\Rondell.settings.json: expected `,` or `}` at line 3 column 5' : '');
        if (!this.settings && !err) {
          this.settings = clone(opts.settings || d);
          // the pill builder needs a Google key: the mock has one (GEMINI_API_KEY is set), unless #mock=nokey
          if (!opts.settings && !/(^|[#&])mock=nokey\b/.test(location.hash)) this.settings.providers.google = { keySource: 'env', env: 'GEMINI_API_KEY', key: '' };
          if (FILES_DEMO[filesDemo(opts)] && filesDemo(opts) !== 'off' && this.settings.files) this.settings.files.on = true;
        }
        reply({
          op: 'loaded', settings: err ? null : clone(this.settings), defaults: d, ...(err ? { error: err } : {}), version: '0.1.0',
          env, languages: opts.languages || ['de', 'en'],   // Windows' (core::route::windows_languages)
          keyLabels: opts.keyLabels || MOCK_KEY_LABELS,   // the symbol keys on the user's layout (settings.rs; controls.js keyLabel)
          monitors: [{ name: '\\\\.\\DISPLAY1', label: 'Display 1 · 2560×1440 (primary)' }, { name: '\\\\.\\DISPLAY2', label: 'Display 2 · 1920×1080' }],
          icons: MOCK_ICONS, userIcons: clone(this.icons),
          mode: matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark',   // settings.rs: the resolved appearance
          noBlur: (location.hash.match(/(?:^|[#&])noblur=(windows10|effects)\b/) || [])[1] || null,   // why Windows can't blur; null: it can
          name: opts.light ? 'Rondell Light' : 'Rondell', light: !!opts.light,   // Rondell Light (src/brand.rs)
          rustyfiles: !!opts.rustyfiles, look: opts.look || null,   // the copy of RustyFiles' store and its look (src/look.rs)
          ...(opts.focus && !this.focused ? { focus: opts.focus } : {}),
        });
        this.focused = true;
        break;
      }
      case 'diagnostics': reply({ op: 'diagnostics', id: m.id, text: MOCK_DIAGNOSTICS }); break;   // diag::report
      case 'iconSave': {   // settings.rs: Icons\<name>.png, never over an existing one
        let n = m.name || 'icon', k = 1;
        while (this.icons.some(x => x.icon === `file:${n}.png`)) n = `${m.name}-${++k}`;
        const u = { icon: `file:${n}.png`, url: 'data:image/png;base64,' + m.data };
        this.icons.push(u);
        reply({ op: 'iconSaved', id: m.id, ok: true, ...u });
        break;
      }
      case 'iconDelete': this.icons = this.icons.filter(x => x.icon !== m.icon); reply({ op: 'iconDeleted', icon: m.icon }); break;
      case 'clipboard': console.log('[mock host] clipboard', m.text); break;
      // the host: the command line (or rondell:// link) for a ring or pill, onto the clipboard
      case 'copyLaunch': console.log('[mock host] copyLaunch', m.kind, m.name); reply({ op: 'copyLaunch', ok: true }); break;
      // settings.rs: the window covers its monitor (the gesture recorder, a drawn area) and names it
      case 'cover': console.log('[mock host] cover', m.on); if (m.on) reply({ op: 'cover', monitor: '\\\\.\\DISPLAY1' }); break;
      // the monitors (device name, physical px); rondellMock.monitors replaces them
      case 'monitors': reply({ op: 'monitors', monitors: opts.monitors || [{ id: '\\\\.\\DISPLAY1', name: 'Display 1', primary: true, w: 2560, h: 1440 }, { id: '\\\\.\\DISPLAY2', name: 'Display 2', primary: false, w: 1920, h: 1080 }] }); break;
      // core::hook::key_held: the keys another program holds; rondellMock.keysHeld lists them (none by default)
      case 'keyProbe': reply({ op: 'keyProbe', held: Object.fromEntries((m.keys || []).map(k => [k, (opts.keysHeld || []).includes(k)])) }); break;
      // the key catch (rondell.exe --catch-keys): off unless rondellMock.keyCatch; a test sends what it would catch through
      // settingsHost({op: 'keyCatch', mods, key} or {op: 'keyCatch', pen}); window.__keyCatch says whether it runs
      case 'keyCatch': window.__keyCatch = !!(opts.keyCatch && m.on); reply({ op: 'keyCatch', started: window.__keyCatch }); break;
      case 'mediaApps': {   // core::media::apps: the apps with sound now, each with its exe's icon (here a coloured dot)
        const dot = c => 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><circle cx="16" cy="16" r="15" fill="${c}"/></svg>`);
        const apps = [{ exe: 'chrome.exe', name: 'Google Chrome', icon: dot('#4285f4') }, { exe: 'spotify.exe', name: 'Spotify', icon: dot('#1ed760') }];
        // a picked app that isn't playing: its icon only (Rondell finds its exe running or in App Paths)
        const icons = Object.fromEntries((m.want || []).filter(e => !apps.some(a => a.exe === e)).map(e => [e, dot('#e8a33d')]));
        reply({ op: 'mediaApps', apps, icons });
        break;
      }
      // core::launcher::programs: the apps open now (with their exe; icons: coloured dots) and the installed ones, with what Run and Window
      // save (an exe's name where App Paths finds it, else its path; a packaged app's Start menu item, Run only);
      // rondellMock.programsPending: that many replies still listing the installed apps; programsMore: that many more installed
      case 'programs': {
        const dot = c => 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><circle cx="16" cy="16" r="15" fill="${c}"/></svg>`);
        const chrome = 'chrome.exe', spotify = 'C:\\Users\\you\\AppData\\Roaming\\Spotify\\Spotify.exe';
        const outlook = 'outlook.exe', code = 'C:\\Users\\you\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe';
        const store = id => `shell:AppsFolder\\${id}`, both = v => ({ run: v, window: v });
        const pending = opts.programsPending > 0;
        if (pending) opts.programsPending--;
        reply({ op: 'programs', pending,
          open: [{ name: 'Google Chrome', title: 'YouTube - Google Chrome', exe: 'chrome.exe', ...both(chrome), icon: dot('#4285f4') }, { name: 'Outlook', title: 'Inbox - Outlook', exe: 'outlook.exe', ...both(outlook), icon: dot('#0a64ad') },
            { name: 'Spotify', title: 'Spotify Premium', exe: 'spotify.exe', ...both(spotify), icon: dot('#1ed760') },
            { name: 'Terminal', title: 'Windows PowerShell', exe: 'windowsterminal.exe', run: store('Microsoft.WindowsTerminal_8wekyb3d8bbwe!App'), window: null, icon: null }],
          installed: pending ? [] : [{ name: 'Calculator', run: store('Microsoft.WindowsCalculator_8wekyb3d8bbwe!App'), window: null }, { name: 'Google Chrome', run: chrome, window: chrome },
            { name: 'Notepad', run: store('Microsoft.WindowsNotepad_8wekyb3d8bbwe!App'), window: null }, { name: 'Outlook', run: outlook, window: outlook },
            { name: 'Paint', run: store('Microsoft.Paint_8wekyb3d8bbwe!App'), window: null }, { name: 'Spotify', run: spotify, window: spotify },
            { name: 'Terminal', run: store('Microsoft.WindowsTerminal_8wekyb3d8bbwe!App'), window: null }, { name: 'Visual Studio Code', run: code, window: code },
            ...Array.from({ length: opts.programsMore || 0 }, (_, i) => both(`tool${i + 1}.exe`)).map((a, i) => ({ name: `Tool ${i + 1}`, ...a }))] });
        break;
      }
      // Show bookmarks: each browser and profile found with its folders; a folder as it is now (an unknown one: an error)
      case 'bookmarks': reply({ op: 'bookmarks', id: m.id, default: 'chrome:Default', sources: mockBmSources(), ...(opts.bookmarks || {}) }); break;
      case 'bookmarkCopy': {
        const path = String(m.folder || 'bar'), parts = path.split('/');
        let f = MOCK_BM[parts[0]];
        for (const t of parts.slice(1)) f = f && f.items.find(x => x.items && bmEsc(x.title) === t);
        reply(opts.bookmarkCopyError || !f ? { op: 'bookmarkCopy', id: m.id, error: opts.bookmarkCopyError || 'That bookmarks folder is gone' }
          : { op: 'bookmarkCopy', id: m.id, title: f.title, items: mockBmItems(f, path, 1) });
        break;
      }
      // core::clipboard::clear: Clear history drops the unpinned copies (rondellMock.clipboardCleared: how many, else 3)
      case 'clipboardClear': reply({ op: 'clipboardClear', id: m.id, cleared: opts.clipboardCleared ?? 3 }); break;
      // fonts.rs: the answer page's own faces and the installed families, sorted
      case 'fonts':
        reply({ op: 'fonts', ok: true, bundled: ['Geist', 'Source Serif 4'], system: ['Arial', 'Cascadia Code', 'Georgia', 'Segoe UI', 'Times New Roman', 'Verdana'] });
        break;
      // App.notes (newest first; an empty note's title is ""): rondellMock.notes, else MOCK_NOTES; rondellMock.notesPending:
      // that many replies before the notes file is read (loaded false, no notes yet)
      case 'notes': {
        const pending = opts.notesPending > 0;
        if (pending) opts.notesPending--;
        reply({ op: 'notes', loaded: !pending, notes: pending ? [] : mockNotes() });
        break;
      }
      case 'soundPlay': console.log('[mock host] soundPlay', m.sound, m.volume); break;   // settings.rs: Rondell plays it, no reply
      case 'mediaBrowse': reply({ op: 'mediaBrowse', path: 'exePick' in opts ? opts.exePick : 'C:\\Program Files\\MusicBee\\MusicBee.exe' }); break;   // the .exe picker
      // Run's Browse… (the Open dialog: programs, shortcuts, scripts, all files): rondellMock.programPick (null: cancelled)
      case 'programBrowse': reply({ op: 'programBrowse', path: 'programPick' in opts ? opts.programPick : 'C:\\Users\\you\\Desktop\\Report tool.lnk' }); break;
      // an apps list's Browse… (the Open dialog, .exe only): rondellMock.appPick (null: cancelled)
      case 'appBrowse': reply({ op: 'appBrowse', path: 'appPick' in opts ? opts.appPick : 'C:\\Tools\\My App.exe' }); break;
      // core::launcher::icon: an Auto-icon Run pill's program's icon (here an orange dot; rondellMock.programIcon: null = none;
      // programIconDelay: ms before it answers, else 40)
      case 'programIcon': setTimeout(() => window.settingsHost({ op: 'programIcon', id: m.id, url: 'programIcon' in opts ? opts.programIcon
        : 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><circle cx="16" cy="16" r="15" fill="#e8a33d"/></svg>') }), opts.programIconDelay || 40); break;
      // Run's prompt bar (app.rs try bar): sends window.rondellMock.barText (else "x"), or cancels with barCancel
      case 'promptBar': setTimeout(() => window.settingsHost(opts.barCancel ? { op: 'promptBarCancelled', id: m.id } : { op: 'promptBarSent', id: m.id, text: opts.barText ?? 'x' }), 300); break;
      // Edit ring's Pick on screen… (app.rs ring placing): shown until ringPlaceEnd, which saves the spot {0.5, 0.25} or
      // cancels; rondellMock.placeCancel: cancelled at once (Escape on the placed ring)
      case 'ringPlace': if (opts.placeCancel) reply({ op: 'ringPlaceCancelled', id: m.id }); break;
      case 'ringPlaceEnd': reply(m.save ? { op: 'ringPlaced', id: m.id, spot: { x: 0.5, y: 0.25 } } : { op: 'ringPlaceCancelled', id: m.id }); break;
      case 'pillTry': {   // Rondell's dry run (engine pill_try), played: AI steps answer with a canned rewrite
        if (opts.onTry) opts.onTry(m);   // a test counts the runs
        const t0 = Date.now(), trace = [];
        let result = '', stop = false;
        // each line carries its step's path, a lane's after its step's (engine dry_step / run_lane)
        // no sample: the clipboard is the selection (Settings is in front, nothing is selected elsewhere); prompt: what the bar sent
        const sample = typeof m.sample === 'string' ? m.sample : MOCK_CLIP;
        // every Set a value's id is empty from the start (engine start_values)
        const names = Object.fromEntries(flatSteps((m.pill || {}).steps || []).filter(s => s.type === 'set' && setId(s.name)).map(s => [setId(s.name), '']));
        // a dial tries one notch up: {scroll} is its notch (engine pill_try)
        const dial = (m.pill || {}).dial, last = dial ? { scroll: String(normNotch(dial.notch)) } : {};
        const mem = { size: opts.shot, vals: {}, last, prompt: m.prompt, names, steps: flatSteps((m.pill || {}).steps || []) };
        // upTo: stop right after that step; a step on its path takes the lane on the path whatever it decided, and says so
        const upTo = Array.isArray(m.upTo) && m.upTo.length ? m.upTo : null;
        // past: a quick Ask AI that didn't ask, whose id's If right after it (reading only its answers) is passed by (engine run_steps)
        const readsOnly = (st, id) => st.type === 'if' && (Array.isArray(st.conds) && st.conds.length ? st.conds : [st]).every(c => (parseRef(ifSource(c)) || {}).id === id);
        const walk = (list, pre = []) => { let past = null; (list || []).forEach((st, i) => {
          if (stop) return;
          const at = [...pre, i], n = trace.length, target = upTo && at.length === upTo.length && at.every((x, j) => x === upTo[j]);
          const via = upTo && at.length < upTo.length && at.every((x, j) => x === upTo[j]) ? upTo[at.length] : null;
          if (past && readsOnly(st, past)) { past = null; if (target || via) stop = true; return; }
          // window.rondellMock.tryError: the first AI step fails with it (no key, a timeout) and the run ends there
          if (opts.tryError && st.type === 'ai' && !isDecide(st)) { trace.push({ step: 'ai', text: opts.tryError, ok: false, path: at }); stop = true; return; }
          // as the engine: a deciding step's line ends with the lane it took to reach the step ("No, …, but the yes steps ran to reach your step", mockThen)
          // up to a later step: a step before it runs without its lanes, as the engine's (run_lane)
          Object.assign(mem, { via, upTo: !!upTo });
          mockTryStep(st, sample, trace, v => { result = v; }, () => { if (!via) stop = true; },
            (lane, key) => { if (!upTo) walk(lane, [...at, key]); }, mem, at);
          past = mem.pass || null; mem.pass = null;
          trace.slice(n).forEach(t => { if (!t.path) t.path = at; });
          if (via) walk(st[via], [...at, via]);
          if (target) stop = true;
        }); };
        walk(m.pill.steps);
        setTimeout(() => window.settingsHost({ op: 'pillTried', id: m.id, trace, result, error: opts.tryError || '' }), /slow/.test(`${m.sample || ''} ${m.prompt || ''}`) ? 4000 : 500 + (Date.now() - t0));
        break;
      }
      case 'actionsRecord': {   // the recorder (core/actions): a sample after a moment, or window.rondellMock.recordError
        const first = { do: 'click', button: 'left', count: 1, app: 'chrome.exe', win: 'inception - Google Search - Google Chrome', at: [412, 318], match: 'exact',
          el: { role: 'Hyperlink', name: 'Inception', id: '', cls: '', path: [['Window', 0], ['Pane', 0], ['Document', 0], ['Group', 2], ['Hyperlink', 0]] }, gap: 900 };
        const actions = [
          ...(m.moves ? [{ do: 'move', app: 'chrome.exe', path: [[40, 60, 0], [180, 140, 220], [412, 318, 560]], gap: 0 }] : []),
          first,
          { do: 'type', text: 'christopher nolan{Enter}', app: 'chrome.exe', gap: 1400 },
          { do: 'scroll', delta: -360, at: [640, 420], app: 'chrome.exe', gap: 700 },
          { do: 'click', button: 'left', count: 1, app: 'game.exe', win: 'Game', at: [120, 340], gap: 1200 },
        ];
        this.recording = { step: m.step, timer: setTimeout(() => {
          this.recording = null;
          window.settingsHost({ op: 'actionsRecorded', step: m.step, ...(opts.recordError ? { error: opts.recordError } : { actions }) });
        }, 600) };
        break;
      }
      case 'actionsStop': {   // the page gave up waiting: Rondell ends the recording and still answers
        const r = this.recording;
        if (!r) break;
        clearTimeout(r.timer);
        this.recording = null;
        setTimeout(() => window.settingsHost({ op: 'actionsRecorded', step: r.step, error: 'Stopped before recording' }), 50);
        break;
      }
      case 'save': {   // settings.rs save(): plainKey is encrypted and never stored; an empty pasted key keeps the saved one
        const s = clone(m.settings), keys = {};
        const old = (this.settings || {}).providers || {};
        for (const k of Object.keys(s.providers || {})) {
          const p = s.providers[k];
          const plain = p.plainKey || '', remove = p.removeKey === true;
          delete p.plainKey; delete p.removeKey;
          if (p.keySource !== 'paste') { p.key = ''; continue; }   // only a pasted key is stored
          if (plain) { p.key = keys[k] = mockEncrypt(plain); }
          else if (remove) p.key = '';
          else if (!p.key && old[k] && old[k].key) p.key = old[k].key;
        }
        // named keys (store.rs save_page): a plainKey is encrypted and dropped, the rest keep their blobs; the reply gives
        // each new blob by name
        const named = {}, list = Array.isArray(s.apiKeys) ? s.apiKeys : [];
        list.forEach(e => { if (e && e.plainKey) { e.key = named[keyName(e.name)] = mockEncrypt(e.plainKey); } });
        s.apiKeys = normApiKeys(list);
        this.settings = s;
        console.log('[mock host] save', s);
        reply({ op: 'saved', ok: true, keys, apiKeys: named });
        break;
      }
      case 'modelMakes':   // engine::generate::models_reply
        reply({ op: 'modelMakes', id: m.id, makes: Object.fromEntries((m.models || []).map(x => [x.id, mockMakes(x.provider, x.model)])) });
        break;
      case 'antigravity': reply({ op: 'antigravity', state: opts.antigravity || 'missing' }); break;   // core::antigravity::state; window.rondellMock.antigravity: "in" | "out"
      case 'localModels': {   // engine::model::local_models: the local server's list (or a compatible provider's), or why there's none
        if (m.provider === 'antigravity') {
          const why = mockAgyError(opts);
          reply(why ? { op: 'localModels', id: m.id, ok: false, error: why }
            : { op: 'localModels', id: m.id, ok: true, models: ['gemini-4-hydrogen-high', 'gemini-4-hydrogen-low', 'claude-sonnet-5.5'], names: ['Gemini Hydrogen (High)', 'Gemini Hydrogen (Low)', 'Claude Sonnet 5.5'] });
          break;
        }
        if (m.provider) {   // Vercel names its models; window.rondellMock.compatStatus: the provider refuses (HTTP status)
          const ids = m.provider === 'vercel' ? ['openai/gpt-5', 'anthropic/claude-sonnet-5.5', 'deepseek/deepseek-chat', 'openai/text-embedding-3-small', 'google/gemini-3-pro']
            : [m.provider + '-chat', m.provider + '-mini'];
          reply(opts.compatStatus ? { op: 'localModels', id: m.id, ok: false, error: 'HTTP ' + opts.compatStatus, status: opts.compatStatus }
            : { op: 'localModels', id: m.id, ok: true, models: ids, ...(m.provider === 'vercel' ? { names: ['GPT-5', 'Claude Sonnet 5.5', 'DeepSeek V3', 'Text Embedding 3 Small', 'Gemini 3 Pro'] } : {}) });
          break;
        }
        const l = ((this.settings || {}).providers || {}).local || {};
        reply(opts.localDown ? { op: 'localModels', id: m.id, ok: false, error: `Server isn't running at ${String(l.baseUrl || LOCAL_BASE).replace(/^https?:\/\/|\/.*$/g, '')}` }
          : { op: 'localModels', id: m.id, ok: true, models: ['qwen3.5:0.8b', 'qwen3.5:9b', 'gemma4:e4b', 'nomic-embed-text:latest'] });
        break;
      }
      case 'builtinStatus': reply({ ...mockBuiltin(opts), id: m.id }); break;   // core::builtin::status
      case 'builtinDownload': {   // a download in ticks (builtinProgress), then the new status; builtinFail: it fails part-way
        const b = mockBuiltin(opts), x = b.models.find(y => y.id === m.model);
        if (!x || MOCK_DL[m.model]) break;
        const total = x.bytes + (b.runtime.installed ? 0 : b.runtime.bytes);
        let got = MOCK_BI[m.model] && MOCK_BI[m.model].got || 0;
        MOCK_BI[m.model] = { state: 'downloading', got, error: '' };
        MOCK_DL[m.model] = setInterval(() => {
          got = Math.min(total, got + Math.ceil(total / 14));
          if (opts.builtinFail && got > total / 3) {
            clearInterval(MOCK_DL[m.model]); delete MOCK_DL[m.model];
            MOCK_BI[m.model] = { state: 'partial', got, error: 'Couldn’t reach huggingface.co. Are you online?' };
            window.settingsHost({ ...mockBuiltin(opts), id: null });
            return;
          }
          if (got < total) { MOCK_BI[m.model].got = got; window.settingsHost({ op: 'builtinProgress', model: m.model, phase: got > total * .9 ? 'checking' : 'model', got, total }); return; }
          clearInterval(MOCK_DL[m.model]); delete MOCK_DL[m.model];
          MOCK_BI[m.model] = { state: 'installed' };
          MOCK_BI.runtime = true;
          if (x.role === 'embed' && ((mock.settings || {}).files || {}).on) MOCK_FS.rerank = true;   // its download brought the reranker
          window.settingsHost({ ...mockBuiltin(opts), id: null });
        }, opts.builtinTick || 90);
        break;
      }
      case 'builtinCancel': {
        if (!MOCK_DL[m.model]) break;
        clearInterval(MOCK_DL[m.model]); delete MOCK_DL[m.model];
        MOCK_BI[m.model].state = 'partial';
        reply({ ...mockBuiltin(opts), id: null });
        break;
      }
      case 'builtinRemove': MOCK_BI[m.model] = { state: 'none' }; reply({ ...mockBuiltin(opts), id: m.id }); break;
      // core::voice: the capture devices (Default and Communications are the page's own rows); voiceDevices: [] for none
      case 'voiceDevices': reply({ op: 'voiceDevices', id: m.id, devices: opts.voiceDevices || [
        { id: '{0.0.1.00000000}.{4f1c-usb}', name: 'Микрофон (USB)' }, { id: '{0.0.1.00000000}.{9a2e-hd}', name: 'Headset Microphone (USB Audio)' }] }); break;
      // core::media::outputs: the active sound outputs (a media step's Output); audioOutputs: [] for none
      case 'audioOutputs': reply({ op: 'audioOutputs', id: m.id, devices: mockOutputs() }); break;
      case 'filesStatus': reply({ ...mockFiles(opts), id: m.id }); break;   // core::files::status_json
      case 'filesPause': console.log('[mock host] filesPause', m.paused); MOCK_FS.paused = m.paused === true; reply({ ...mockFiles(opts), id: null }); break;
      case 'filesDelete': {   // core::files::delete: file search goes off, the index goes
        if (this.settings && this.settings.files) this.settings.files.on = false;
        MOCK_FS.deleted = true;
        reply({ ...mockFiles(opts), id: m.id });
        break;
      }
      case 'filesWhy': reply(mockWhy(m)); break;   // core::files::why_json
      // the folder picker (settings.rs picked); folderLocal: its `local` (false: a drive mapped to a share, which the page
      // can't tell from the path)
      case 'filesFolder': {
        const path = 'folderPick' in opts ? opts.folderPick : 'D:\\Work';
        reply({ op: 'filesFolder', path, ...(path ? { local: 'folderLocal' in opts ? opts.folderLocal : true } : {}) }); break;
      }
      case 'chatsPick': reply({ op: 'chatsPick', path: 'chatsPick' in opts ? opts.chatsPick : 'C:\\Users\\you\\Downloads\\chatgpt-export.zip' }); break;   // the Open dialog (.zip, .json, .html)
      case 'chatsImport':   // core::answers::import: progress, then the counts; window.rondellMock.chatsError: it fails
        console.log('[mock host] chatsImport', m.path);
        setTimeout(() => window.settingsHost({ op: 'chatsProgress', n: 600 }), 100);
        setTimeout(() => window.settingsHost(opts.chatsError ? { op: 'chatsImported', ok: false, error: opts.chatsError }
          : { op: 'chatsImported', ok: true, added: 1204, updated: 0, same: 0, skipped: 0, cut: false }), opts.chatsMs || 400);
        break;
      case 'keyValue': {   // settings.rs provider_key / env_value
        const p = m.provider && ((this.settings || {}).providers || {})[m.provider];
        const val = !m.provider ? (env.some(e => e.name === m.env && e.set) ? 'mock-env-' + m.env : '')
          : !p ? '' : p.keySource === 'paste' ? mockDecrypt(p.key) : p.keySource === 'env' && env.some(e => e.name === p.env && e.set) ? 'mock-env-' + p.env : '';
        reply({ op: 'keyValue', provider: m.provider, env: m.env, value: val });
        break;
      }
      case 'export': {   // the browser's download stands in for the Save dialog
        const a = h('a', { href: URL.createObjectURL(new Blob([JSON.stringify(m.settings, null, 2)], { type: 'application/json' })), download: 'Rondell settings.json' });
        a.click();
        reply({ op: 'exported', ok: true, path: 'Rondell settings.json' });
        break;
      }
      case 'import': {   // and a file input for the Open dialog
        const inp = h('input', { type: 'file', accept: '.json,application/json', hidden: true });
        inp.addEventListener('change', async () => {
          const f = inp.files[0];
          inp.remove();
          if (!f) { reply({ op: 'imported', ok: false }); return; }
          try {
            const s = JSON.parse((await f.text()).replace(/^﻿/, ''));
            if (!s || typeof s !== 'object' || Array.isArray(s)) throw new Error('That file has no Rondell settings in it.');
            reply({ op: 'imported', ok: true, settings: s, name: f.name });
          } catch (e) { reply({ op: 'imported', ok: false, error: e instanceof SyntaxError ? `${f.name}: not valid JSON` : e.message }); }
        });
        document.body.append(inp);
        inp.click();
        break;
      }
      case 'agentBuild': {   // canned replies from keywords ("error 401", "rate minute", "offline", "silent"…: a failed call, or none); the catalog goes to the log for tests/agent-eval.js
        console.log('[mock host] agentBuild', m, AG.busy && AG.busy.cat);
        // no key: Rust's own error, before any call (Endpoint::missing)
        const why = m.preset.provider === 'antigravity' && mockAgyError(opts);
        const err = why ? { error: why.replace('Antigravity CLI ', '').slice(0, 40), status: 0, detail: why } : m.preset.provider !== 'antigravity' && keyStatus(m.preset.provider).tone !== 'ok' ? { error: 'No API key set', status: 0, detail: 'No API key set' } : window.RondellAgent.mockError(m);
        if (err && err.silent) break;   // Rondell never answers: the page's own wait ends it
        setTimeout(() => window.settingsHost(err ? { op: 'agentBuilt', id: m.id, text: '', ...err }
          : { op: 'agentBuilt', id: m.id, text: window.RondellAgent.mockReply(m, S.settings.models), error: '' }), 600);
        break;
      }
      // Rondell keeps the closed window's page loaded a while and says so; opened again, it sends {op: 'shown'} (a test
      // sends that through settingsHost) and the page loads afresh
      case 'close': console.log('[mock host] close'); reply({ op: 'hidden' }); break;
      case 'drag': (window.mockDrags = window.mockDrags || []).push([m.dx, m.dy]); break;   // (tests read what a drag would move)
      // the welcome window's practice: Rondell mimics every run while it's on and says what happened; here there's no ring,
      // so mockPracticeBeat(n) plays beat n's real events (1: Clean up's run, then its paste over the text)
      case 'practice':
        (window.mockPractice = window.mockPractice || []).push(!!m.on);
        if (!m.on) break;
        window.mockPracticeCanned = m.canned;
        window.mockPracticeBeat = n => {
          if (n > 1) { reply({ op: 'practiceRing', ring: 'nothing', gesture: n === 3 }); return; }
          reply({ op: 'practiceRing', ring: 'text', gesture: false });
          reply({ op: 'practiced', id: 'sel_clean', label: 'Clean up', prompt: false });
          const t = document.querySelector('.wl-try');
          t.textContent = WL_PRACTICE[1];
          t.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertFromPaste' }));
        };
        break;
      case 'welcome': (window.mockWelcome = window.mockWelcome || []).push(!!m.on); break;   // (Rondell answers nothing: no ring opens meanwhile)
    }
  },
};
